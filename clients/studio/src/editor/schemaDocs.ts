// The documentation schemas carry for their elements and attributes, for
// the hover cards of document tabs: RELAX NG's `a:documentation` (as in the
// TEI schemas, where it is the Guidelines' one-line description) and XSD's
// `xs:documentation`. Read from the schema texts by pattern, as the
// Urðr-XML VS Code extension reads them (urdr-db/vs-code-extension,
// extension/src/docs.ts), so both show the same text; keep the two in step.
// Studio fetches the texts itself (decision on this thread: no protocol
// change), from the schemas the outline says it read.

export interface SchemaDocs {
  /** By local name; one text per name, the first found. */
  elements: Map<string, string>;
  attributes: Map<string, string>;
}

function clean(s: string): string {
  return s
    .replace(/<[^>]+>/g, "")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&amp;/g, "&")
    .replace(/\s+/g, " ")
    .trim();
}

/** The documentation in `texts`, by local name. */
export function readDocs(texts: readonly string[]): SchemaDocs {
  const docs: SchemaDocs = { elements: new Map(), attributes: new Map() };
  const add = (map: Map<string, string>, name: string, doc: string) => {
    const local = name.slice(name.indexOf(":") + 1);
    if (doc && !map.has(local)) map.set(local, doc);
  };
  for (const text of texts) {
    // RELAX NG: <element name="p"> then <a:documentation>, before any
    // other pattern.
    for (const m of text.matchAll(/<(element|attribute)\s[^>]*?name="([^"]+)"[^>]*>\s*<[\w:]*documentation[^>]*>([\s\S]*?)<\/[\w:]*documentation>/g)) {
      add(m[1] === "element" ? docs.elements : docs.attributes, m[2]!, clean(m[3]!));
    }
    // XSD: <xs:element name="x"><xs:annotation><xs:documentation>
    for (const m of text.matchAll(/<\w+:(element|attribute)\s[^>]*?name="([^"]+)"[^>]*>\s*<\w+:annotation[^>]*>\s*<\w+:documentation[^>]*>([\s\S]*?)<\/\w+:documentation>/g)) {
      add(m[1] === "element" ? docs.elements : docs.attributes, m[2]!, clean(m[3]!));
    }
  }
  return docs;
}
