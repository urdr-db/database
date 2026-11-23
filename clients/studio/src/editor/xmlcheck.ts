// Checks and tidies XML in the document editor, in the browser.
//
// The well-formedness check uses the browser's own XML parser, which stops
// at the first error and names its line and column. The server parses the
// document again when it is saved and refuses it if it is not well-formed,
// so this check only tells the user sooner.

/** Something wrong in the text, with where it is (lines and columns
 * count from 1). */
export interface Problem {
  severity: "error" | "warning";
  message: string;
  line: number;
  column: number;
  /** Where the problem was found: the browser's parser, the server's
   * schema validator, or the browser's check of ids and references
   * (`xmlrefs.ts`). */
  source: "well-formedness" | "schema" | "references";
  /** How many characters to mark; without it, the word or tag the
   * problem starts at. */
  length?: number;
  /** The schema constraint broken, such as `cvc-datatype-valid.1.2.1`. */
  constraint?: string;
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

interface Node_ {
  start?: Token & { kind: "start" };
  end?: Token & { kind: "end" };
  children: (Node_ | Token)[];
}

function isNode(n: Node_ | Token): n is Node_ {
  return "children" in n;
}

/** Whether an element's children may go on lines of their own: it has no
 * text but whitespace and no CDATA, and does not ask to keep its spaces.
 * Mixed content, as in `<p>a <hi>b</hi> c</p>`, is left exactly as it is,
 * since a new line there would change the text. */
function elementOnly(n: Node_): boolean {
  if (n.start?.preserve) return false;
  let any = false;
  for (const c of n.children) {
    if (isNode(c)) any = true;
    else if (c.kind === "text") {
      if (c.text.trim()) return false;
    } else if (c.kind === "other" && c.cdata) return false;
    else any = true;
  }
  return any;
}

function raw(n: Node_ | Token): string {
  if (!isNode(n)) return n.text;
  return (n.start?.text ?? "") + n.children.map(raw).join("") + (n.end?.text ?? "");
}

/**
 * `text` with element-only content indented two spaces a level. Every tag,
 * attribute, entity and comment keeps its exact characters, and so do
 * text, mixed content and elements with `xml:space="preserve"`; only the
 * whitespace between elements changes. Returns an error message instead
 * when the text is not well-formed.
 */
export function formatXml(text: string): { text: string } | { error: string } {
  const problems = checkWellFormed(text);
  if (problems.length) return { error: `Fix line ${problems[0]!.line} first: ${problems[0]!.message}` };
  const root: Node_ = { children: [] };
  const stack = [root];
  for (const t of tokens(text)) {
    const top = stack[stack.length - 1]!;
    if (t.kind === "start" && !t.empty) {
      const n: Node_ = { start: t, children: [] };
      top.children.push(n);
      stack.push(n);
    } else if (t.kind === "start") top.children.push({ start: t, children: [] });
    else if (t.kind === "end") {
      top.end = t;
      stack.pop();
    } else top.children.push(t);
  }
  const lines: string[] = [];
  const write = (n: Node_ | Token, depth: number) => {
    const pad = INDENT.repeat(depth);
    if (!isNode(n)) {
      if (n.kind === "text") return;
      lines.push(pad + n.text);
      return;
    }
    if (!elementOnly(n)) {
      lines.push(pad + raw(n));
      return;
    }
    lines.push(pad + n.start!.text);
    for (const c of n.children) write(c, depth + 1);
    lines.push(pad + n.end!.text);
  };
  // Outside the document element only markup is allowed, one a line.
  for (const c of root.children) write(c, 0);
  // No line break after the document element: the server does not keep
  // whitespace outside it, so the saved text matches the stored one.
  return { text: lines.join("\n") };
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
  const steps = pathSteps(path);
  const elements = steps.filter((s) => !s.attribute);
  const attribute = steps.find((s) => s.attribute);
  if (!elements.length) return undefined;
  // For each open element: how many children of each name it has had.
  const seen: Map<string, number>[] = [new Map()];
  // How many open elements match the path so far, in order.
  let matched = 0;
  let depth = 0;
  let offset = 0;
  for (const t of tokens(text)) {
    const at = offset;
    offset += t.text.length;
    if (t.kind === "end") {
      seen.pop();
      if (matched === depth) matched--;
      depth--;
      continue;
    }
    if (t.kind !== "start") continue;
    const name = localName(/^<([^\s/>]+)/.exec(t.text)?.[1] ?? "");
    const counts = seen[seen.length - 1]!;
    const n = (counts.get(name) ?? 0) + 1;
    counts.set(name, n);
    const step = elements[depth];
    const hit = matched === depth && step !== undefined && step.local === name && step.position === n;
    if (hit && depth + 1 === elements.length) {
      let found = at;
      if (attribute) {
        const a = new RegExp(`\\s((?:[^\\s=:]+:)?${attribute.local.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")})\\s*=`).exec(t.text);
        if (a) found = at + a.index + 1;
      }
      const before = text.slice(0, found);
      const line = before.split("\n").length;
      return { line, column: found - before.lastIndexOf("\n") };
    }
    if (t.empty) {
      continue;
    }
    depth++;
    seen.push(new Map());
    if (hit) matched++;
  }
  return undefined;
}
