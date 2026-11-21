// One mapping from syntax tags to the syntax classes of docs/studio/design.md,
// used by the editor and by the static highlighting of results.
import type { ReactNode } from "react";
import { createElement } from "react";
import { StreamLanguage, type Language } from "@codemirror/language";
import { xQuery } from "@codemirror/legacy-modes/mode/xquery";
import { xmlLanguage } from "@codemirror/lang-xml";
import { highlightCode, tagHighlighter, tags as t } from "@lezer/highlight";

export const highlighter = tagHighlighter([
  { tag: [t.keyword, t.modifier, t.operatorKeyword, t.processingInstruction], class: "t-kw" },
  { tag: [t.definition(t.variableName), t.function(t.variableName)], class: "t-fn" },
  { tag: t.tagName, class: "t-tag" },
  { tag: t.attributeName, class: "t-attr" },
  { tag: [t.namespace, t.documentMeta], class: "t-ns" },
  { tag: t.variableName, class: "t-var" },
  { tag: [t.string, t.attributeValue, t.special(t.string)], class: "t-str" },
  { tag: [t.number, t.atom, t.character, t.bool], class: "t-num" },
  { tag: [t.comment, t.blockComment, t.lineComment], class: "t-com" },
  {
    tag: [t.punctuation, t.bracket, t.angleBracket, t.paren, t.squareBracket, t.brace, t.operator, t.definitionOperator],
    class: "t-punct",
  },
]);

export const xqueryLanguage: Language = StreamLanguage.define(xQuery);
export { xmlLanguage };

export type CodeKind = "xml" | "xquery" | "plain";

/** `code` as React nodes with syntax classes; plain text stays as it is. */
export function highlighted(code: string, kind: CodeKind): ReactNode[] {
  if (kind === "plain") return [code];
  const lang = kind === "xml" ? xmlLanguage : xqueryLanguage;
  const out: ReactNode[] = [];
  let text = "";
  const flush = () => {
    if (text) out.push(text);
    text = "";
  };
  highlightCode(
    code,
    lang.parser.parse(code),
    highlighter,
    (piece, classes) => {
      if (!classes) {
        text += piece;
        return;
      }
      flush();
      out.push(createElement("span", { key: out.length, className: classes }, piece));
    },
    () => {
      text += "\n";
    },
  );
  flush();
  return out;
}
