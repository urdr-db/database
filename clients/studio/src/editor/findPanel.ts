// The editor's find and replace bar, drawn as a Studio toolbar rather than
// CodeMirror's default panel (docs/studio/design.md, "Find and replace").
// It works like the default: the same commands, keys and query state.
import {
  closeSearchPanel,
  findNext,
  findPrevious,
  getSearchQuery,
  replaceAll,
  replaceNext,
  SearchQuery,
  selectMatches,
  setSearchQuery,
} from "@codemirror/search";
import { runScopeHandlers, type EditorView, type Panel, type ViewUpdate } from "@codemirror/view";

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  attrs: Record<string, string> = {},
  children: (Node | string)[] = [],
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  node.append(...children);
  return node;
}

/** CodeMirror's `createPanel` for `search()`. */
export function findPanel(view: EditorView): Panel {
  let query = getSearchQuery(view.state);
  const field = (name: string, label: string, value: string, main = false) => {
    const input = el("input", { class: "cm-textfield", name, placeholder: label, "aria-label": label, form: "", spellcheck: "false" });
    if (main) input.setAttribute("main-field", "true");
    input.value = value;
    return input;
  };
  const option = (name: string, checked: boolean) => {
    const input = el("input", { type: "checkbox", name, form: "" });
    input.checked = checked;
    return input;
  };
  const button = (name: string, label: string, run: (v: EditorView) => boolean, title?: string) => {
    const b = el("button", { type: "button", class: "cm-button", name, ...(title ? { title } : {}) }, [label]);
    b.addEventListener("click", () => run(view));
    return b;
  };

  const search = field("search", "Find", query.search, true);
  const replace = field("replace", "Replace", query.replace);
  const matchCase = option("case", query.caseSensitive);
  const regexp = option("re", query.regexp);
  const word = option("word", query.wholeWord);

  const commit = () => {
    const next = new SearchQuery({
      search: search.value,
      caseSensitive: matchCase.checked,
      regexp: regexp.checked,
      wholeWord: word.checked,
      replace: replace.value,
    });
    if (!next.eq(query)) {
      query = next;
      view.dispatch({ effects: setSearchQuery.of(next) });
    }
  };
  for (const input of [search, replace]) {
    input.addEventListener("input", commit);
    input.addEventListener("change", commit);
  }
  for (const input of [matchCase, regexp, word]) input.addEventListener("change", commit);

  const close = el("button", { type: "button", class: "cm-search-close", name: "close", "aria-label": "Close", title: "Close (Esc)" }, ["×"]);
  close.addEventListener("click", () => closeSearchPanel(view));

  const findRow = el("div", { class: "cm-search-row" }, [
    button("prev", "Previous", findPrevious, "Previous match (Shift+Enter)"),
    button("next", "Next", findNext, "Next match (Enter)"),
    button("select", "Select all", selectMatches),
    el("label", { class: "cm-search-option" }, [matchCase, "Match case"]),
    el("label", { class: "cm-search-option" }, [regexp, "Regular expression"]),
    el("label", { class: "cm-search-option" }, [word, "Whole word"]),
  ]);
  const replaceRow = el("div", { class: "cm-search-row" }, [
    button("replace", "Replace", replaceNext),
    button("replaceAll", "Replace all", replaceAll),
  ]);
  const dom = el("div", { class: "cm-search" }, [search, findRow, ...(view.state.readOnly ? [] : [replace, replaceRow]), close]);

  dom.addEventListener("keydown", (e) => {
    if (runScopeHandlers(view, e, "search-panel")) e.preventDefault();
    else if (e.key === "Enter" && e.target === search) {
      e.preventDefault();
      (e.shiftKey ? findPrevious : findNext)(view);
    } else if (e.key === "Enter" && e.target === replace) {
      e.preventDefault();
      replaceNext(view);
    }
  });

  return {
    dom,
    top: true,
    mount: () => search.select(),
    update(update: ViewUpdate) {
      for (const tr of update.transactions)
        for (const effect of tr.effects)
          if (effect.is(setSearchQuery) && !effect.value.eq(query)) {
            query = effect.value;
            search.value = query.search;
            replace.value = query.replace;
            matchCase.checked = query.caseSensitive;
            regexp.checked = query.regexp;
            word.checked = query.wholeWord;
          }
    },
  };
}
