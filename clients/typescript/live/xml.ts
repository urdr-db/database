// Test helper for comparing stored and fetched documents.

/**
 * The document with the whitespace a parser does not report made uniform:
 * inside start and end tags, between top-level nodes, and at the end. Two
 * documents with equal results are the same document in the sense of
 * architecture invariant 21; the server only promises that much.
 */
export function sameMarkup(xml: string): string {
  let out = "";
  let i = 0;
  let depth = 0;
  const skipTo = (end: string) => {
    const j = xml.indexOf(end, i);
    const stop = j < 0 ? xml.length : j + end.length;
    out += xml.slice(i, stop);
    i = stop;
  };
  while (i < xml.length) {
    if (xml.startsWith("<!--", i)) skipTo("-->");
    else if (xml.startsWith("<![CDATA[", i)) skipTo("]]>");
    else if (xml.startsWith("<?", i)) skipTo("?>");
    else if (xml.startsWith("<!", i)) skipTo(">");
    else if (xml[i] === "<") {
      // A tag: collapse whitespace outside attribute values.
      const end = xml[i + 1] === "/";
      let tag = "";
      let quote = "";
      for (i++; i < xml.length; i++) {
        const c = xml[i]!;
        if (quote) {
          tag += c;
          if (c === quote) quote = "";
        } else if (c === '"' || c === "'") {
          tag += c;
          quote = c;
        } else if (c === ">") {
          i++;
          break;
        } else if (/\s/.test(c)) {
          if (!tag.endsWith(" ")) tag += " ";
        } else tag += c;
      }
      tag = tag.replace(/ ?= ?/g, "=").replace(/ ?(\/?)$/, "$1");
      const empty = tag.endsWith("/");
      out += `<${tag}>`;
      depth += end ? -1 : empty ? 0 : 1;
    } else {
      const j = xml.indexOf("<", i);
      const stop = j < 0 ? xml.length : j;
      const text = xml.slice(i, stop);
      out += depth === 0 ? text.trim() : text;
      i = stop;
    }
  }
  return out;
}
