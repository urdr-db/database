// Checks and tidies XML in the document editor, in the browser.
//
// `checkWellFormed` uses the browser's own XML parser, which stops at the
// first error and names its line and column. Saving and formatting use it;
// the check after each pause in typing runs Urdr's parser in a worker
// instead (`quickCheck.ts`) and uses this one only when Studio was built
// without that module. The server parses the
// document again when it is saved and refuses it if it is not well-formed,
// so this check only tells the user sooner.

import { format, type FormatOptions } from "./format";
import type { Fix } from "./fixes";

/** Something wrong in the text, with where it is (lines and columns
 * count from 1). */
export interface Problem {
  severity: "error" | "warning";
  message: string;
  line: number;
  column: number;
  /** Where the problem was found: the browser's parser, the server's
   * schema validator, or the browser's check of ids and references
   * (`xmlrefs.ts`), or, in a stylesheet tab, the browser's compile of the
   * stylesheet (`staticCheck` in `offlineCheck.ts`). */
  source: "well-formedness" | "schema" | "references" | "xslt";
  /** How many characters to mark; without it, the word or tag the
   * problem starts at. */
  length?: number;
  /** The schema constraint broken, such as `cvc-datatype-valid.1.2.1`. */
  constraint?: string;
  /** Quick fixes for a schema problem (`fixes.ts`), for the text it was
   * found in. */
  fixes?: Fix[];
}

const PARSERERROR_NS = ["http://www.w3.org/1999/xhtml", "http://www.mozilla.org/newlayout/xml/parsererror.xml"];

function parserError(doc: Document): Element | undefined {
  for (const el of Array.from(doc.getElementsByTagName("parsererror"))) {
    if (PARSERERROR_NS.includes(el.namespaceURI ?? "")) return el;
  }
  return undefined;
}

/** The line, column and message in a parser error's text. Chromium and
 * WebKit say "error on line 3 at column 7: …"; Firefox says "XML Parsing
 * Error: … Line Number 3, Column 7:". */
export function readParserError(text: string): { line: number; column: number; message: string } {
  const chromium = /line (\d+) at column (\d+):\s*([^\n]*)/.exec(text);
  if (chromium) return { line: Number(chromium[1]), column: Number(chromium[2]), message: tidy(chromium[3]!) };
  const firefox = /XML Parsing Error:\s*([^\n]*)[\s\S]*?Line Number (\d+), Column (\d+)/.exec(text);
  if (firefox) return { line: Number(firefox[2]), column: Number(firefox[3]), message: tidy(firefox[1]!) };
  return { line: 1, column: 1, message: tidy(text.split("\n").find((l) => l.trim()) ?? "The document is not well-formed") };
}

function tidy(message: string): string {
  const m = message.trim().replace(/\s+/g, " ");
  return m ? m[0]!.toUpperCase() + m.slice(1) : "The document is not well-formed";
}

function parse(text: string): Document {
  return new DOMParser().parseFromString(text, "application/xml");
}

/** The first well-formedness error in `text`, if any. */
export function checkWellFormed(text: string): Problem[] {
  if (!text.trim()) return [{ severity: "error", message: "The document is empty", line: 1, column: 1, source: "well-formedness" }];
  const err = parserError(parse(text));
  if (!err) return [];
  // Firefox keeps the source line in a child; it is not part of the message.
  const source = err.querySelector("sourcetext");
  const raw = (err.querySelector("div")?.textContent ?? err.firstChild?.textContent ?? err.textContent ?? "").replace(source?.textContent ?? "\u0000", "");
  const at = readParserError(raw || (err.textContent ?? ""));
  return [{ severity: "error", ...at, source: "well-formedness" }];
}

const INDENT = "  ";

export type Token =
  | { kind: "start"; text: string; empty: boolean; preserve: boolean }
  | { kind: "end"; text: string }
  | { kind: "text"; text: string }
  | { kind: "other"; text: string; cdata: boolean };

/** Splits well-formed XML into its markup and text, each kept exactly as
 * written. */
export function tokens(text: string): Token[] {
  const out: Token[] = [];
  let i = 0;
  const until = (end: string, from: number) => {
    const j = text.indexOf(end, from);
    return j < 0 ? text.length : j + end.length;
  };
  while (i < text.length) {
    if (text[i] !== "<") {
      const j = text.indexOf("<", i);
      const end = j < 0 ? text.length : j;
      out.push({ kind: "text", text: text.slice(i, end) });
      i = end;
      continue;
    }
    let end: number;
    if (text.startsWith("<!--", i)) end = until("-->", i + 4);
    else if (text.startsWith("<![CDATA[", i)) {
      end = until("]]>", i + 9);
      out.push({ kind: "other", text: text.slice(i, end), cdata: true });
      i = end;
      continue;
    } else if (text.startsWith("<?", i)) end = until("?>", i + 2);
    else if (text.startsWith("<!", i)) {
      // A DOCTYPE, with its internal subset in brackets.
      let depth = 0;
      let quote = "";
      end = i + 2;
      for (; end < text.length; end++) {
        const c = text[end]!;
        if (quote) {
          if (c === quote) quote = "";
        } else if (c === '"' || c === "'") quote = c;
        else if (c === "[") depth++;
        else if (c === "]") depth--;
        else if (c === ">" && depth === 0) break;
      }
      end++;
    } else {
      // A tag: `>` inside a quoted attribute value does not end it.
      let quote = "";
      end = i + 1;
      for (; end < text.length; end++) {
        const c = text[end]!;
        if (quote) {
          if (c === quote) quote = "";
        } else if (c === '"' || c === "'") quote = c;
        else if (c === ">") break;
      }
      end++;
      const tag = text.slice(i, end);
      if (tag.startsWith("</")) out.push({ kind: "end", text: tag });
      else out.push({ kind: "start", text: tag, empty: tag.endsWith("/>"), preserve: /\sxml:space\s*=\s*["']preserve["']/.test(tag) });
      i = end;
      continue;
    }
    out.push({ kind: "other", text: text.slice(i, end), cdata: false });
    i = end;
  }
  return out;
}

/**
 * `text` with element-only content indented two spaces a level (Format
 * and Indent, `format.ts`). Every tag, attribute, entity and comment keeps
 * its exact characters, and so do text, mixed content and elements with
 * `xml:space="preserve"`; only the whitespace between elements changes.
 * `mixed` says whether the schema lets an element hold text, so that one
 * holding only elements now, such as an empty-looking TEI `<p>`, is kept
 * too. Returns an error message instead when the text is not well-formed.
 */
export function formatXml(text: string, mixed?: FormatOptions["mixed"]): { text: string } | { error: string } {
  const problems = checkWellFormed(text);
  if (problems.length) return { error: `Fix line ${problems[0]!.line} first: ${problems[0]!.message}` };
  const out = format(text, { indent: INDENT, mixed });
  if (out === undefined) return { error: "The tags do not match, so the text was not formatted." };
  // No line break after the document element: the server does not keep
  // whitespace outside it, so the saved text matches the stored one.
  return { text: out.replace(/\r?\n$/, "") };
}

/** One step of a validator path: an element with its position among the
 * siblings of the same name, or an attribute. */
interface Step {
  attribute: boolean;
  local: string;
  position: number;
}

/** The steps of a path such as `/Q{urn:x}letters[1]/p:letter[2]/@n`. */
export function pathSteps(path: string): Step[] {
  const steps: Step[] = [];
  const re = /\/(@)?(?:Q\{[^}]*\})?(?:[^/:[\]{}@]+:)?([^/[\]{}@]+)(?:\[(\d+)\])?/gy;
  let m: RegExpExecArray | null;
  while ((m = re.exec(path))) steps.push({ attribute: !!m[1], local: m[2]!, position: Number(m[3] ?? 1) });
  return steps;
}

function localName(qname: string): string {
  return qname.slice(qname.indexOf(":") + 1);
}

/** Where the node a validator path names starts in `text`: its start tag,
 * or its attribute's name. Elements are matched by local name, which is
 * how the text writes them whatever their namespace. */
export function locate(text: string, path: string): { line: number; column: number } | undefined {
  return locateAll(text, [path])[0];
}

/** `locate` for many paths at once, in one pass over `text`: a schema
 * check of a large document reports many problems, and reading the text
 * again for each would take seconds. */
export function locateAll(text: string, paths: readonly string[]): ({ line: number; column: number } | undefined)[] {
  // Each path as the key of its element ("TEI[1]/text[1]/body[1]"), and
  // the attribute it names, if any.
  const wanted = paths.map((path) => {
    const steps = pathSteps(path);
    const elements = steps.filter((s) => !s.attribute);
    return { key: elements.length ? elements.map((s) => `${s.local}[${s.position}]`).join("/") : undefined, attribute: steps.find((s) => s.attribute) };
  });
  const keys = new Set(wanted.flatMap((w) => (w.key === undefined ? [] : [w.key])));
  /** Where each wanted element's start tag is, and its text. */
  const starts = new Map<string, { at: number; tag: string }>();
  // For each open element: its key, and how many children of each name it has had.
  const open: { key: string; seen: Map<string, number> }[] = [{ key: "", seen: new Map() }];
  let offset = 0;
  if (keys.size) {
    for (const t of tokens(text)) {
      const at = offset;
      offset += t.text.length;
      if (t.kind === "end") {
        if (open.length > 1) open.pop();
        continue;
      }
      if (t.kind !== "start") continue;
      const name = localName(/^<([^\s/>]+)/.exec(t.text)?.[1] ?? "");
      const parent = open[open.length - 1]!;
      const n = (parent.seen.get(name) ?? 0) + 1;
      parent.seen.set(name, n);
      const key = parent.key ? `${parent.key}/${name}[${n}]` : `${name}[${n}]`;
      if (keys.has(key) && !starts.has(key)) {
        starts.set(key, { at, tag: t.text });
        if (starts.size === keys.size) break;
      }
      if (!t.empty) open.push({ key, seen: new Map() });
    }
  }
  const found = wanted.map((w) => {
    const start = w.key === undefined ? undefined : starts.get(w.key);
    if (!start) return undefined;
    if (w.attribute) {
      const a = new RegExp(`\\s((?:[^\\s=:]+:)?${w.attribute.local.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")})\\s*=`).exec(start.tag);
      if (a) return start.at + a.index + 1;
    }
    return start.at;
  });
  // Lines and columns, counting the line breaks once, in order.
  const order = found.map((at, i) => ({ at, i })).filter((x): x is { at: number; i: number } => x.at !== undefined).sort((a, b) => a.at - b.at);
  const out: ({ line: number; column: number } | undefined)[] = found.map(() => undefined);
  let line = 1;
  let lineStart = 0;
  let pos = 0;
  for (const { at, i } of order) {
    for (let nl = text.indexOf("\n", pos); nl !== -1 && nl < at; nl = text.indexOf("\n", nl + 1)) {
      line++;
      lineStart = nl + 1;
    }
    pos = Math.max(pos, at);
    out[i] = { line, column: at - lineStart + 1 };
  }
  return out;
}
