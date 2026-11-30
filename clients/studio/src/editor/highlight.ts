// One mapping from syntax tags to the syntax classes of docs/studio/design.md,
// used by the editor and by the static highlighting of results.
import type { ReactNode } from "react";
import { createElement } from "react";
import { StreamLanguage, type Language } from "@codemirror/language";
import { xQuery } from "@codemirror/legacy-modes/mode/xquery";
import { shell } from "@codemirror/legacy-modes/mode/shell";
import { toml } from "@codemirror/legacy-modes/mode/toml";
import { json, typescript } from "@codemirror/legacy-modes/mode/javascript";
import { rust } from "@codemirror/legacy-modes/mode/rust";
import { xmlLanguage } from "@codemirror/lang-xml";
import { highlightCode, tagHighlighter, tags as t } from "@lezer/highlight";

export const highlighter = tagHighlighter([
  { tag: [t.keyword, t.modifier, t.operatorKeyword, t.processingInstruction], class: "t-kw" },
  { tag: [t.definition(t.variableName), t.function(t.variableName)], class: "t-fn" },
  { tag: t.tagName, class: "t-tag" },
  { tag: [t.attributeName, t.propertyName], class: "t-attr" },
  { tag: [t.typeName, t.className, t.standard(t.variableName)], class: "t-fn" },
  { tag: t.meta, class: "t-ns" },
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

/** The other languages the guides show, highlighted but never edited. */
const OTHERS = {
  shell: StreamLanguage.define(shell),
  toml: StreamLanguage.define(toml),
  json: StreamLanguage.define(json),
  typescript: StreamLanguage.define(typescript),
  rust: StreamLanguage.define(rust),
};

/** "session" is a terminal transcript: `$` and `urdr>` prompts with what
 * was typed after them, and the output in between. */
export type CodeKind = "xml" | "xquery" | "plain" | keyof typeof OTHERS | "session";

/** The names a code block's language goes by. */
const ALIASES: Record<string, CodeKind> = {
  xquery: "xquery",
  xq: "xquery",
  xpath: "xquery",
  xml: "xml",
  xsl: "xml",
  xslt: "xml",
  html: "xml",
  svg: "xml",
  sh: "shell",
  bash: "shell",
  shell: "shell",
  zsh: "shell",
  toml: "toml",
  json: "json",
  ts: "typescript",
  typescript: "typescript",
  js: "typescript",
  javascript: "typescript",
  rust: "rust",
  rs: "rust",
  console: "session",
  session: "session",
};

/** A prompt at the start of a transcript's line: the shell's or `urdr
 * shell`'s, with its continuation and transaction forms. */
const PROMPT = /^(\$ |urdr(?: \[[^\]]*\])?> |\s*\.\.> )/;

/**
 * How to highlight a code block of language `lang` (as written after its
 * fence; empty when none): a known language by any of its names; a block
 * with no language, or `text`, whose lines start with prompts, as a
 * transcript; anything else as plain text.
 */
export function codeKind(lang: string, text: string): CodeKind {
  const known = ALIASES[lang.toLowerCase()];
  if (known) return known;
  if ((lang === "" || lang === "text") && text.split("\n").some((l) => PROMPT.test(l))) return "session";
  return "plain";
}

/** A piece of highlighted code: its text and its syntax class, if any. */
type Piece = { text: string; className?: string };

/** `code` as React nodes with syntax classes; plain text stays as it is. */
export function highlighted(code: string, kind: CodeKind): ReactNode[] {
  return pieces(code, kind).map((p, key) => (p.className ? createElement("span", { key, className: p.className }, p.text) : p.text));
}

/** How many lines go in each block of `highlightedBlocks`. */
const BLOCK_LINES = 100;

/**
 * `code` as `highlighted` makes it, cut into blocks of `BLOCK_LINES` lines,
 * each a `<span class="code-block">`. A stylesheet can then let the browser
 * skip laying out the blocks out of sight (`content-visibility: auto`), so
 * a long text costs little to lay out again when its box changes width, as
 * while a panel is resized. The text, its selection and copying stay the same.
 *
 * With `blockChars`, a block also ends after about that many characters,
 * between two pieces, even inside a line. A browser lays out one long line
 * of many spans very slowly (a 270 kB document serialized on one line
 * takes it some 20 s), so a long line is cut into blocks too; the cut then
 * shows as a line break, much like the wrapping it replaces, and a copied
 * selection gets a line break there.
 */
export function highlightedBlocks(code: string, kind: CodeKind, blockChars = Infinity): ReactNode[] {
  const blocks: ReactNode[] = [];
  let nodes: ReactNode[] = [];
  let lines = 0;
  let chars = 0;
  const close = () => {
    if (nodes.length) blocks.push(createElement("span", { key: blocks.length, className: "code-block" }, nodes));
    nodes = [];
    lines = 0;
    chars = 0;
  };
  const add = (text: string, className?: string) => {
    if (text) nodes.push(className ? createElement("span", { key: nodes.length, className }, text) : text);
    chars += text.length;
  };
  for (const p of pieces(code, kind)) {
    let from = 0;
    for (let nl = p.text.indexOf("\n"); nl >= 0; nl = p.text.indexOf("\n", nl + 1)) {
      if (++lines < BLOCK_LINES) continue;
      add(p.text.slice(from, nl + 1), p.className);
      from = nl + 1;
      close();
    }
    add(p.text.slice(from), p.className);
    if (chars >= blockChars) close();
  }
  close();
  return blocks;
}

function pieces(code: string, kind: CodeKind): Piece[] {
  if (kind === "plain") return [{ text: code }];
  if (kind === "session") return session(code);
  const lang = kind === "xml" ? xmlLanguage : kind === "xquery" ? xqueryLanguage : OTHERS[kind];
  const out: Piece[] = [];
  let text = "";
  const flush = () => {
    if (text) out.push({ text });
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
      out.push({ text: piece, className: classes });
    },
    () => {
      text += "\n";
    },
  );
  flush();
  return out;
}

/**
 * A transcript: each prompt in the punctuation colour; after `$`, the
 * command as shell; after `urdr>`, a `\command` as a keyword with its
 * arguments, or a query as XQuery. The output between prompts is muted,
 * or highlighted as XML or JSON when it is that.
 */
function session(code: string): Piece[] {
  const out: Piece[] = [];
  let output: string[] = [];
  const flush = () => {
    if (!output.length) return;
    const text = output.join("\n");
    const first = text.trimStart()[0];
    if (first === "<") out.push(...pieces(text, "xml"));
    else if (first === "[" || first === "{") out.push(...pieces(text, "json"));
    else out.push({ text, className: "t-out" });
    out.push({ text: "\n" });
    output = [];
  };
  for (const line of code.split("\n")) {
    const prompt = PROMPT.exec(line)?.[0];
    if (!prompt) {
      output.push(line);
      continue;
    }
    flush();
    out.push({ text: prompt, className: "t-punct" });
    const rest = line.slice(prompt.length);
    const command = /^(\\[\w-]+)(.*)$/.exec(rest);
    if (prompt.startsWith("$")) out.push(...pieces(rest, "shell"));
    else if (command) out.push({ text: command[1]!, className: "t-kw" }, { text: command[2]! });
    else out.push(...pieces(rest, "xquery"));
    out.push({ text: "\n" });
  }
  flush();
  // No newline after the last line.
  if (out.at(-1)?.text === "\n") out.pop();
  return out;
}
