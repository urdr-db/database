// Helpers for stylesheet tabs (work package X-03): what a new stylesheet
// starts with, how its parameters are written, and how its outputs are
// named and shown.
import type { CodeKind } from "../editor/highlight";

/** A new stylesheet tab's text: the identity transformation, which copies
 * the source unchanged, a safe place to start editing from. */
export const NEW_STYLESHEET = `<xsl:stylesheet version="3.0"
    xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <!-- Ctrl+Enter runs the stylesheet over the Source document. -->
  <xsl:template match="@* | node()">
    <xsl:copy>
      <xsl:apply-templates select="@* | node()"/>
    </xsl:copy>
  </xsl:template>
</xsl:stylesheet>
`;

const XSLT_NS = "http://www.w3.org/1999/XSL/Transform";

/** Whether `text` is an XSLT stylesheet: its outermost element is
 * `xsl:stylesheet`, `xsl:transform` or `xsl:package` in the XSLT
 * namespace, or it is a simplified stylesheet with `xsl:version`. */
export function isStylesheet(text: string): boolean {
  // The first start tag that is not a declaration, comment or PI.
  const m = /<([A-Za-z_][\w.-]*:)?([A-Za-z_][\w.-]*)(\s[^>]*)?>/.exec(text.replace(/<!--[\s\S]*?-->|<\?[\s\S]*?\?>|<!DOCTYPE[^>[]*(\[[\s\S]*?\])?\s*>/g, ""));
  if (!m) return false;
  const [, prefix = "", local, attributes = ""] = m;
  if (!attributes.includes(XSLT_NS)) return false;
  if (["stylesheet", "transform", "package"].includes(local!)) {
    const p = prefix.slice(0, -1);
    const declared = new RegExp(`xmlns${p ? `:${p}` : ""}\\s*=\\s*["']${XSLT_NS}["']`);
    return declared.test(attributes);
  }
  return /\s[\w.-]+:version\s*=/.test(attributes);
}

/** The schema languages whose rulebooks people paste into a stylesheet
 * tab by mistake, by the namespace and name of their root element. */
const SCHEMAS: { ns: string; roots: string[]; what: string; ext: string; link: string }[] = [
  { ns: "http://www.w3.org/2001/XMLSchema", roots: ["schema"], what: "an XML Schema", ext: "xsd", link: 'xsi:noNamespaceSchemaLocation="letters.xsd"' },
  { ns: "http://relaxng.org/ns/structure/1.0", roots: ["grammar", "element"], what: "a RELAX NG schema", ext: "rng", link: '<?xml-model href="letters.rng"?>' },
  { ns: "http://purl.oclc.org/dsdl/schematron", roots: ["schema"], what: "a Schematron schema", ext: "sch", link: '<?xml-model href="letters.sch"?>' },
];

/** Why `text` cannot run as a stylesheet because it is a schema, or
 * undefined. A schema run as XSLT fails with a puzzling error (an
 * `xs:schema` root reads as a simplified stylesheet without
 * `xsl:version`, XTSE0150), so Studio says what the text is and how a
 * schema is used instead, without sending it. */
export function schemaNotStylesheet(text: string): { text: string; hint: string } | undefined {
  const m = /<([A-Za-z_][\w.-]*:)?([A-Za-z_][\w.-]*)(\s[^>]*)?>/.exec(text.replace(/<!--[\s\S]*?-->|<\?[\s\S]*?\?>|<!DOCTYPE[^>[]*(\[[\s\S]*?\])?\s*>/g, ""));
  if (!m) return undefined;
  const [, prefix = "", local, attributes = ""] = m;
  const p = prefix.slice(0, -1);
  const schema = SCHEMAS.find(({ ns, roots }) => roots.includes(local!) && new RegExp(`xmlns${p ? `:${p}` : ""}\\s*=\\s*["']${ns}["']`).test(attributes));
  if (!schema) return undefined;
  return {
    text: `This is ${schema.what}, not an XSLT stylesheet, so it cannot be run as one.`,
    hint: `A schema checks documents rather than transforming them. Store it in the database as a .${schema.ext} file, then point your documents to it, as ${schema.link} does for a schema stored next to them, or pick it under "Check against schema…" in Browse.`,
  };
}

/** A stylesheet tab's parameters, written one `name = value` per line;
 * blank lines and lines starting with `#` are left out. Values are strings. */
export function parseParameters(text: string | undefined): { parameters: Record<string, string>; error?: string } {
  const parameters: Record<string, string> = {};
  for (const [i, raw] of (text ?? "").split("\n").entries()) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const eq = line.indexOf("=");
    const name = (eq < 0 ? line : line.slice(0, eq)).trim();
    if (eq < 0 || !/^(Q\{[^}]*\})?[A-Za-z_][\w.-]*$/.test(name)) {
      return { parameters, error: `Parameter line ${i + 1} should read "name = value".` };
    }
    parameters[name] = line.slice(eq + 1).trim();
  }
  return { parameters };
}

/** One result of running a stylesheet, as Studio keeps it. */
export interface Output {
  /** Empty for the principal result; else `xsl:result-document`'s href. */
  href: string;
  method: string;
  mediaType: string;
  text: string;
}

export function outputKind(o: Output): CodeKind {
  return o.method === "text" || o.method === "json" || o.method === "adaptive" ? "plain" : "xml";
}

/** The `href` of the document's `<?xml-stylesheet?>` instruction for an
 * XSLT stylesheet, before its root element: one whose `type` names XSLT
 * or XML, or, without a type, whose `href` ends in `.xsl` or `.xslt`. */
export function xmlStylesheetHref(text: string): string | undefined {
  const root = text.search(/<[A-Za-z_]/);
  const prolog = root < 0 ? text : text.slice(0, root);
  for (const m of prolog.matchAll(/<\?xml-stylesheet\s([\s\S]*?)\?>/g)) {
    const pseudo = (name: string) => new RegExp(`\\b${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)')`).exec(m[1]!);
    const href = pseudo("href");
    const value = href && (href[1] ?? href[2]);
    if (!value) continue;
    const type = pseudo("type");
    const kind = type ? (type[1] ?? type[2] ?? "").trim().toLowerCase() : undefined;
    if (kind ? ["text/xsl", "application/xslt+xml", "text/xml", "application/xml"].includes(kind) : /\.xslt?$/i.test(value)) return value;
  }
  return undefined;
}

/** Whether a browser can show the output as a page. */
export function previewable(o: Output): boolean {
  return o.method === "html" || o.method === "xhtml" || o.mediaType === "text/html";
}

/** A file name to download an output under. */
export function outputFileName(o: Output, stylesheet: string): string {
  if (o.href) {
    const name = o.href.slice(o.href.lastIndexOf("/") + 1);
    if (name) return name;
  }
  const base = stylesheet.replace(/\.(xslt?|xml)$/i, "") || "result";
  const ext = { html: "html", xhtml: "xhtml", text: "txt", json: "json", adaptive: "txt" }[o.method] ?? "xml";
  return `${base}.${ext}`;
}
