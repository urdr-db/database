// Completion shared by query and document tabs: a drop-down of what fits
// at the cursor, and the highlighted entry previewed as ghost text after
// the cursor. Enter or Tab takes it, Esc closes the list, Ctrl/⌘. (as
// VS Code's quick fix) or Ctrl+Space opens it wherever the cursor is.
import { Prec, type EditorState, type Extension } from "@codemirror/state";
import { Decoration, EditorView, ViewPlugin, WidgetType, keymap, type DecorationSet, type ViewUpdate } from "@codemirror/view";
import {
  acceptCompletion,
  autocompletion,
  completionKeymap,
  completionStatus,
  selectedCompletion,
  startCompletion,
  type Completion,
  type CompletionSource,
} from "@codemirror/autocomplete";

/** The text an entry puts in, when its `apply` is a function. */
const ghosts = new WeakMap<Completion, string>();

/** Records the text `c` inserts, for the ghost text, and returns `c`. */
export function withGhost<C extends Completion>(c: C, text: string): C {
  ghosts.set(c, text);
  return c;
}

/** What `c` inserts. */
function insertText(c: Completion): string {
  return ghosts.get(c) ?? (typeof c.apply === "string" ? c.apply : c.label);
}

/**
 * The part of `text` still to be typed after `before`, the line up to the
 * cursor: the longest end of `before` that starts `text`, ignoring case,
 * is taken as typed already. `undefined` when the rest would be empty.
 */
export function ghostRest(before: string, text: string): string | undefined {
  const lower = text.toLowerCase();
  const tail = before.toLowerCase();
  for (let n = Math.min(text.length, tail.length); n >= 0; n--) {
    if (lower.startsWith(tail.slice(tail.length - n))) return text.length > n ? text.slice(n) : undefined;
  }
  return undefined;
}

/** The ghost text at the cursor of `state`, if the drop-down is open. */
export function ghostAt(state: EditorState): { pos: number; text: string } | undefined {
  if (completionStatus(state) !== "active") return undefined;
  const c = selectedCompletion(state);
  const sel = state.selection.main;
  if (!c || !sel.empty) return undefined;
  const line = state.doc.lineAt(sel.head);
  // Only at the end of a word: text right after the cursor would be overdrawn.
  if (/[\w.:-]/.test(state.doc.sliceString(sel.head, Math.min(sel.head + 1, line.to)))) return undefined;
  const text = ghostRest(state.doc.sliceString(line.from, sel.head), insertText(c).split("\n")[0]!);
  return text ? { pos: sel.head, text } : undefined;
}

class Ghost extends WidgetType {
  constructor(readonly text: string) {
    super();
  }
  eq(other: Ghost) {
    return other.text === this.text;
  }
  toDOM() {
    const span = document.createElement("span");
    span.className = "cm-ghost";
    span.setAttribute("aria-hidden", "true");
    span.textContent = this.text;
    return span;
  }
  ignoreEvent() {
    return true;
  }
}

const ghostText = ViewPlugin.fromClass(
  class {
    decorations: DecorationSet;
    constructor(view: EditorView) {
      this.decorations = this.build(view.state);
    }
    update(u: ViewUpdate) {
      this.decorations = this.build(u.state);
    }
    build(state: EditorState): DecorationSet {
      const g = ghostAt(state);
      return g ? Decoration.set([Decoration.widget({ widget: new Ghost(g.text), side: 1 }).range(g.pos)]) : Decoration.none;
    }
  },
  { decorations: (p) => p.decorations },
);

export const completionTheme = EditorView.theme({
  ".cm-ghost": { color: "var(--faint)", fontStyle: "italic", pointerEvents: "none" },
  ".cm-tooltip.cm-tooltip-autocomplete": { padding: "4px" },
  ".cm-tooltip.cm-tooltip-autocomplete > ul": {
    fontFamily: "var(--font-code)",
    fontSize: "12.5px",
    maxHeight: "16em",
    minWidth: "240px",
  },
  ".cm-tooltip.cm-tooltip-autocomplete > ul > li": { padding: "2px 8px", borderRadius: "5px", lineHeight: "20px" },
  ".cm-tooltip.cm-tooltip-autocomplete > ul > li[aria-selected]": { backgroundColor: "var(--accent-2-tint)", color: "var(--text)" },
  ".cm-completionDetail": { color: "var(--muted)", fontStyle: "normal", marginLeft: "12px" },
  ".cm-completionMatchedText": { textDecoration: "none", color: "var(--accent-2)", fontWeight: "600" },
  ".cm-completionIcon": { width: "1.4em", opacity: "0.7" },
  ".cm-tooltip.cm-completionInfo": { padding: "6px 10px", maxWidth: "360px", fontSize: "12.5px" },
});

/** Completion from `sources`, with the drop-down, ghost text and keys. */
export function completion(sources?: CompletionSource[]): Extension[] {
  return [
    autocompletion({ override: sources, icons: false, maxRenderedOptions: 80, defaultKeymap: false }),
    // Above the editor's own keys, so that Tab and Enter take an entry
    // while the drop-down is open and indent or break the line otherwise.
    Prec.high(keymap.of([...completionKeymap, { key: "Tab", run: acceptCompletion }, { key: "Mod-.", run: startCompletion, preventDefault: true }])),
    ghostText,
    completionTheme,
  ];
}
