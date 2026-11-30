// One look for every problem the editors show (design C of the hint
// popup, docs/studio/design.md, "Problems in popups").
//
// A problem shows as a block on a tint of its severity: a dot, the
// message (cut after three lines, with a way to read the rest), the kind
// of check that found it (schema, references, a query's error code), and
// its quick fixes as small buttons, three at first and the rest behind
// "+N more". The same block appears wherever a problem is shown in a
// popup: in the hover card of an attribute or element name
// (`xmlHover.ts`), when pointing at any other marked text, and when
// pointing at a problem's dot in the gutter.
//
// CodeMirror draws the last two itself, with its own layout: the message,
// the fixes as a row of dark buttons, and the source under them. Rather
// than replace its tooltips (and the way they stay open, `hoverCone.ts`),
// `problemPopups` hands them each problem with `renderMessage` set to the
// block, and hides CodeMirror's own buttons and source line.
import type { Extension } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { forEachDiagnostic, lintGutter, linter, type Diagnostic } from "@codemirror/lint";

export function el<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  e.className = className;
  if (text !== undefined) e.textContent = text;
  return e;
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
export function actButton(className: string, label: (string | HTMLElement)[], title: string, act: () => void): HTMLButtonElement {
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
export function toggle(className: string, text: string, act: (b: HTMLButtonElement) => void): HTMLButtonElement {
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

/** Where a marked problem is now, or null once a check replaced it. */
type Where = () => { from: number; to: number } | null;

/** A problem's block. `mount` runs once the block is on the page and
 * offers the rest of a message only when it was cut. */
export function problemBlock(view: EditorView, d: Diagnostic, where: Where): { dom: HTMLElement; mount: () => void } {
  const block = el("div", `cm-attrHint-problem cm-attrHint-problem-${d.severity}`);
  const line = el("div", "cm-attrHint-problemLine");
  const body = el("div", "cm-attrHint-problemBody");
  const text = el("div", "cm-attrHint-message cm-attrHint-clamped", d.message);
  const more = toggle("cm-attrHint-link", "Show the whole message", (b) => {
    text.classList.remove("cm-attrHint-clamped");
    b.remove();
  });
  more.hidden = true;
  body.append(text, more);
  if (d.source) body.append(el("div", "cm-attrHint-source", d.source));
  line.append(el("span", "cm-attrHint-dot"), body);
  block.append(line);
  const actions = view.state.readOnly ? [] : (d.actions ?? []);
  if (actions.length) {
    const row = el("div", "cm-attrHint-fixes");
    const buttons = actions.map((a) =>
      actButton("cm-attrHint-fix", fixLabel(a.name), a.name, () => {
        const at = where();
        if (at) a.apply(view, at.from, at.to);
      }),
    );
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
  return { dom: block, mount: () => (more.hidden = text.scrollHeight <= text.clientHeight + 1) };
}

/** Where `d` is marked now. */
function whereNow(view: EditorView, d: Diagnostic): { from: number; to: number } | null {
  let found: { from: number; to: number } | null = null;
  forEachDiagnostic(view.state, (x, from, to) => {
    if (x === d) found = { from, to };
  });
  return found;
}

/** Runs `f` once `dom` is on the page, so that it can be measured. */
function whenShown(dom: HTMLElement, f: () => void, tries = 10) {
  requestAnimationFrame(() => (dom.isConnected ? f() : tries > 0 && whenShown(dom, f, tries - 1)));
}

/** Each problem with its block as the message CodeMirror shows. */
function asBlocks(diagnostics: readonly Diagnostic[]): Diagnostic[] {
  return diagnostics.map((d) => ({
    ...d,
    renderMessage: (view: EditorView) => {
      const { dom, mount } = problemBlock(view, d, () => whereNow(view, d));
      whenShown(dom, mount);
      return dom;
    },
  }));
}

/** The block's look, shared by every popup that shows a problem. */
export const problemTheme = EditorView.theme({
  // A problem: its message and quick fixes on a tint of its severity.
  ".cm-attrHint-problem": {
    display: "grid",
    gap: "8px",
    padding: "8px 10px",
    borderRadius: "7px",
    fontFamily: "var(--font-ui)",
    fontSize: "var(--sm)",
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
  ".cm-attrHint-source": { color: "var(--muted)", fontSize: "var(--xs)" },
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

  // CodeMirror's problem list, from the gutter or marked text: the blocks
  // are the card, edge to edge with no glass around them, as wide as the
  // hover cards at most; a hairline parts the problems of one line.
  ".cm-tooltip:has(> .cm-tooltip-lint)": { padding: "0", maxWidth: "400px", overflow: "hidden" },
  ".cm-tooltip-lint": { display: "grid", margin: "0", padding: "0" },
  ".cm-tooltip-lint .cm-attrHint-problem": { padding: "10px 12px", borderRadius: "0" },
  ".cm-tooltip-lint .cm-diagnostic": { padding: "0", margin: "0", border: "0", background: "none" },
  ".cm-tooltip-lint .cm-diagnostic + .cm-diagnostic": { borderTop: "1px solid var(--border)" },
  ".cm-tooltip-lint .cm-diagnosticText": { display: "block" },
  // The block has the fixes and the source; CodeMirror's copies go.
  ".cm-tooltip-lint .cm-diagnosticAction, .cm-tooltip-lint .cm-diagnosticSource": { display: "none" },
});

/** The problem dots in the gutter and the popups of marked problems,
 * each problem drawn as its block. Use in place of `lintGutter()`. */
export function problemPopups(): Extension {
  return [lintGutter({ tooltipFilter: asBlocks }), linter(null, { tooltipFilter: asBlocks }), problemTheme];
}
