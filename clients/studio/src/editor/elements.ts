// Elements in an XML text, for the element actions (Surround with Tags,
// Delete Element Tags, Split, Join, Rename; issue #666): the tags with
// their positions, matched into elements. Tolerant of documents being
// edited: a stray end tag is skipped and an element without one runs to
// its parent's end tag, or the end.
//
// Ported from the Urðr-XML VS Code extension
// (urdr-db/vs-code-extension, extension/src/elements.ts), which has the
// same actions; keep the two in step.
export interface Tag {
  kind: "start" | "end" | "empty";
  name: string;
  /** The whole tag, `<` to `>`. */
  start: number;
  end: number;
  /** The name in it. */
  nameStart: number;
  nameEnd: number;
}

export interface Element {
  open: Tag;
  /** The end tag; none for `<x/>` or an element never closed. */
  close?: Tag;
  /** Where its content begins and ends (empty for `<x/>`). */
  contentStart: number;
  contentEnd: number;
  /** Where the element ends: after its end tag, or after `<x/>`. */
  end: number;
  depth: number;
}

const NAME_START = /[A-Za-z_:\u00C0-\uFFFF]/;
const NAME_CHAR = /[-.\w:\u00B7\u00C0-\uFFFF]/;

/** Every tag in `text`, in order. */
export function tags(text: string): Tag[] {
  const out: Tag[] = [];
  const skipTo = (from: number, close: string) => {
    const at = text.indexOf(close, from);
    return at < 0 ? text.length : at + close.length;
  };
  let i = text.indexOf("<");
  while (i >= 0 && i < text.length) {
    if (text.startsWith("<!--", i)) i = skipTo(i + 4, "-->");
    else if (text.startsWith("<![CDATA[", i)) i = skipTo(i + 9, "]]>");
    else if (text.startsWith("<?", i)) i = skipTo(i + 2, "?>");
    else if (text.startsWith("<!", i)) {
      // A DOCTYPE, perhaps with an internal subset in [ ].
      let j = i + 2;
      let depth = 0;
      while (j < text.length && !(text[j] === ">" && depth === 0)) {
        if (text[j] === "[") depth++;
        else if (text[j] === "]") depth--;
        else if (text[j] === '"' || text[j] === "'") j = Math.max(j, text.indexOf(text[j]!, j + 1));
        if (j < 0) j = text.length;
        j++;
      }
      i = j + 1;
    } else {
      const isEnd = text[i + 1] === "/";
      const nameStart = i + (isEnd ? 2 : 1);
      if (!NAME_START.test(text[nameStart] ?? "")) {
        i = text.indexOf("<", i + 1);
        continue;
      }
      let nameEnd = nameStart + 1;
      while (nameEnd < text.length && NAME_CHAR.test(text[nameEnd]!)) nameEnd++;
      // The tag ends at the first > outside quotes; another < first means
      // it was never finished.
      let j = nameEnd;
      let quote = "";
      while (j < text.length) {
        const c = text[j]!;
        if (quote) {
          if (c === quote) quote = "";
        } else if (c === '"' || c === "'") quote = c;
        else if (c === ">" || c === "<") break;
        j++;
      }
      if (text[j] !== ">") {
        i = j < text.length ? j : -1;
        continue;
      }
      const kind = isEnd ? "end" : text[j - 1] === "/" ? "empty" : "start";
      out.push({ kind, name: text.slice(nameStart, nameEnd), start: i, end: j + 1, nameStart, nameEnd });
      i = j + 1;
    }
    i = text.indexOf("<", i);
  }
  return out;
}

/** The elements of `text`, in document order. */
export function elements(text: string): Element[] {
  const out: Element[] = [];
  const stack: Element[] = [];
  for (const t of tags(text)) {
    if (t.kind === "empty") {
      out.push({ open: t, contentStart: t.end, contentEnd: t.end, end: t.end, depth: stack.length });
    } else if (t.kind === "start") {
      const e: Element = { open: t, contentStart: t.end, contentEnd: text.length, end: text.length, depth: stack.length };
      out.push(e);
      stack.push(e);
    } else {
      const at = stack.map((e) => e.open.name).lastIndexOf(t.name);
      if (at < 0) continue;
      const e = stack[at]!;
      // Elements opened inside it and never closed end here too.
      for (const inner of stack.splice(at)) {
        inner.contentEnd = t.start;
        inner.end = t.start;
      }
      e.close = t;
      e.end = t.end;
    }
  }
  return out;
}

/** The innermost element whose tags or content hold `offset`. */
export function elementAt(text: string, offset: number): Element | undefined {
  let best: Element | undefined;
  for (const e of elements(text)) {
    if (e.open.start < offset && offset < e.end && (!best || e.depth > best.depth)) best = e;
  }
  return best;
}

/** A change to the text: replace `start`..`end` with `text`. */
export interface Edit {
  start: number;
  end: number;
  text: string;
}

/** Removes the tags of the element at `offset`, keeping its content.
 * An empty element goes entirely. */
export function deleteTags(text: string, offset: number): Edit[] | undefined {
  const e = elementAt(text, offset);
  if (!e) return undefined;
  if (!e.close) return e.open.kind === "empty" ? [{ start: e.open.start, end: e.open.end, text: "" }] : undefined;
  return [
    { start: e.close.start, end: e.close.end, text: "" },
    { start: e.open.start, end: e.open.end, text: "" },
  ];
}

/** The attributes of a start tag, as written, without `xml:id` and `id`,
 * which must not repeat. */
function attributesToCopy(text: string, tag: Tag): string {
  const inner = text.slice(tag.nameEnd, tag.end - (tag.kind === "empty" ? 2 : 1));
  return inner.replace(/\s+(?:xml:)?id\s*=\s*(?:"[^"]*"|'[^']*')/g, "").replace(/\s+$/, "");
}

/** Splits the element whose content holds `offset` into two, there: the
 * second gets the first's attributes, but not its id. Gives the edit and
 * where the caret goes. */
export function split(text: string, offset: number): { edit: Edit; caret: number } | undefined {
  let best: Element | undefined;
  for (const e of elements(text)) {
    if (e.close && e.contentStart <= offset && offset <= e.contentEnd && (!best || e.depth > best.depth)) best = e;
  }
  if (!best) return undefined;
  const name = best.open.name;
  const insert = `</${name}><${name}${attributesToCopy(text, best.open)}>`;
  return { edit: { start: offset, end: offset, text: insert }, caret: offset + insert.length };
}

const sameAttributes = (text: string, a: Tag, b: Tag) =>
  attributesToCopy(text, a).trim().split(/\s+/).sort().join(" ") === attributesToCopy(text, b).trim().split(/\s+/).sort().join(" ");

/** Joins the two sibling elements on either side of `offset` when they
 * have the same name and attributes: `<hi>a</hi> <hi>b</hi>` becomes
 * `<hi>a b</hi>`. The caret may be between them or in the tags that
 * meet. */
export function join(text: string, offset: number): Edit | undefined {
  const all = elements(text);
  for (let k = 0; k < all.length; k++) {
    const a = all[k]!;
    if (!a.close) continue;
    const b = all.find((x) => x.depth === a.depth && x.open.start >= a.end);
    if (!b || !b.close) continue;
    if (offset < a.close.start || offset > b.open.end) continue;
    const between = text.slice(a.end, b.open.start);
    if (between.trim() || b.open.name !== a.open.name || !sameAttributes(text, a.open, b.open)) return undefined;
    return { start: a.close.start, end: b.open.end, text: between ? " " : "" };
  }
  return undefined;
}

/** The names of the start and end tag of the element whose tag name
 * holds `offset`, for renaming both at once. */
export function tagNames(text: string, offset: number): Array<{ start: number; end: number }> | undefined {
  for (const e of elements(text)) {
    const ranges = [e.open, e.close].filter((t): t is Tag => t !== undefined).map((t) => ({ start: t.nameStart, end: t.nameEnd }));
    if (ranges.some((r) => r.start <= offset && offset <= r.end)) return e.open.kind === "empty" ? ranges.slice(0, 1) : e.close ? ranges : undefined;
  }
  return undefined;
}

/** The innermost element whose content holds `from`..`to`: the parent a
 * new element wrapping that range would have. Undefined at the top. */
export function parentOf(text: string, from: number, to: number): Element | undefined {
  let best: Element | undefined;
  for (const e of elements(text)) {
    if (e.open.kind !== "empty" && e.contentStart <= from && to <= e.contentEnd && (!best || e.depth > best.depth)) best = e;
  }
  return best;
}

/** What `from`..`to` holds at its own top level: the names of the
 * elements that start there, and whether there is text besides them
 * (white space aside). Text inside those elements does not count. */
export function contentOf(text: string, from: number, to: number): { children: string[]; text: boolean } {
  const all = elements(text).filter((e) => e.open.start >= from && e.open.start < to);
  const top = Math.min(...all.map((e) => e.depth));
  const children = new Set<string>();
  let rest = "";
  let at = from;
  for (const e of all) {
    if (e.depth !== top) continue;
    children.add(e.open.name);
    rest += text.slice(at, e.open.start);
    at = Math.min(e.end, to);
  }
  rest += text.slice(at, to);
  // Comments, PIs and CDATA sections: CDATA is text, the others are not.
  rest = rest.replace(/<!--[\s\S]*?(-->|$)|<\?[\s\S]*?(\?>|$)/g, "").replace(/<!\[CDATA\[([\s\S]*?)(\]\]>|$)/g, "$1");
  // Stray tags of elements that started before the range.
  rest = rest.replace(/<\/?[^>]*>?/g, "");
  return { children: [...children], text: rest.trim().length > 0 };
}
