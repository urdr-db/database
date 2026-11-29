// Checks the references inside one document, in the browser: ids that
// are used twice, ids that are not names, and references to ids that no
// element has.
//
// Three kinds of attribute count:
// - `xml:id`, and attributes the document's own DTD declares `ID`, give
//   an element its id. Ids must be unique and be names without a colon.
// - Attributes the DTD declares `IDREF` or `IDREFS` hold one id or
//   several, each of which some element must have.
// - TEI's pointer attributes (`target`, `ref`, `corresp`, `who` and the
//   others whose values are `teidata.pointer`) on elements in the TEI
//   namespace or in none: each part of the value that is `#name` points
//   at the element with that `xml:id` in the same document. Pointers into
//   other documents (`persons.xml#p1`) are not checked, but are listed
//   for going to them (`outside`); pointers to other schemes (`psn:p1`)
//   and XPointer forms (`#xpath(…)`) are left alone.
//
// An XSD names `xs:ID` and `xs:IDREF` types itself, and the server's
// schema check reports breaks of them; the editor drops the findings
// here that it also reports. An external DTD is not read, so a
// reference it alone would explain is only a warning.
import { tokens, type Problem } from "./xmlcheck";

export const TEI_NS = "http://www.tei-c.org/ns/1.0";
const XML_NS = "http://www.w3.org/XML/1998/namespace";

/** The TEI attributes whose values are one or more `teidata.pointer`. */
export const POINTER_ATTRIBUTES: ReadonlySet<string> = new Set([
  "active",
  "ana",
  "calendar",
  "change",
  "copyOf",
  "corresp",
  "datingMethod",
  "datingPoint",
  "decls",
  "ed",
  "edRef",
  "exclude",
  "facs",
  "feats",
  "from",
  "hand",
  "lemmaRef",
  "mergedIn",
  "mutual",
  "new",
  "next",
  "nymRef",
  "origin",
  "passive",
  "period",
  "prev",
  "ref",
  "rendition",
  "resp",
  "sameAs",
  "scheme",
  "scribeRef",
  "scriptRef",
  "select",
  "since",
  "source",
  "spanTo",
  "start",
  "synch",
  "target",
  "targetEnd",
  "to",
  "url",
  "who",
  "wit",
]);

/** How an attribute refers: by bare id (`IDREF`, `IDREFS`) or by `#id`
 * (a TEI pointer). */
export type ReferenceKind = "idref" | "idrefs" | "pointer";

/** The `ID`, `IDREF` and `IDREFS` attributes a DTD declares, by element
 * and attribute name as written. */
export type Declared = Map<string, Map<string, "ID" | "IDREF" | "IDREFS">>;

interface Attribute {
  name: string;
  /** The value as written, between the quotes. */
  raw: string;
  /** Where the value starts in the text. */
  at: number;
}

/** An id an element has. */
export interface IdDefinition {
  id: string;
  /** The element's name as written. */
  element: string;
  /** Where the value starts in the text, and its length. */
  at: number;
  length: number;
  /** Whether the DTD declares the attribute, rather than it being
   * `xml:id`, so the server's DTD validation checks it too. */
  dtd?: boolean;
}

interface Reference {
  kind: ReferenceKind;
  id: string;
  at: number;
  length: number;
}

/** A TEI pointer into another document, such as `persons.xml#p1`. */
export interface OutsidePointer {
  /** The document, as written: a relative or absolute path, no scheme. */
  document: string;
  id: string;
  /** Where the whole pointer is in the text, and its length. */
  at: number;
  length: number;
}

/** What {@link analyse} finds in a text. */
export interface Analysis {
  /** Every id, in document order; the same id can be there twice. */
  ids: IdDefinition[];
  /** Plain `id` attributes outside the TEI namespace, which pointers in
   * documents without `xml:id` often name. */
  plainIds: Set<string>;
  references: Reference[];
  /** Pointers into other documents, which the check leaves alone. */
  outside: OutsidePointer[];
  invalid: IdDefinition[];
  declared: Declared;
  /** Whether part of the DTD is outside the document, so it may declare
   * ids this check does not know. */
  externalDtd: boolean;
}

const NAME_START = "A-Za-z_\\u00C0-\\u00D6\\u00D8-\\u00F6\\u00F8-\\u02FF\\u0370-\\u037D\\u037F-\\u1FFF\\u200C-\\u200D\\u2070-\\u218F\\u2C00-\\u2FEF\\u3001-\\uD7FF\\uF900-\\uFDCF\\uFDF0-\\uFFFD";
const NAME_CHAR = `${NAME_START}\\-.0-9\\u00B7\\u0300-\\u036F\\u203F-\\u2040`;
/** A name without a colon (an NCName), as an id must be. */
const NCNAME = new RegExp(`^[${NAME_START}][${NAME_CHAR}]*$`);

/** Whether `s` can be an id. */
export function isNcName(s: string): boolean {
  return NCNAME.test(s);
}

const ENTITIES: Record<string, string> = { lt: "<", gt: ">", amp: "&", quot: '"', apos: "'" };

/** `raw` with its character and predefined entity references replaced. */
function decode(raw: string): string {
  if (!raw.includes("&")) return raw;
  return raw.replace(/&(#x[0-9A-Fa-f]+|#[0-9]+|[A-Za-z]+);/g, (m, ref: string) => {
    if (ref[0] === "#") {
      const code = ref[1] === "x" ? parseInt(ref.slice(2), 16) : parseInt(ref.slice(1), 10);
      return Number.isFinite(code) && code <= 0x10ffff ? String.fromCodePoint(code) : m;
    }
    return ENTITIES[ref] ?? m;
  });
}

/** The parts of a value split at whitespace, with where each starts. */
function parts(raw: string, at: number): { text: string; at: number; length: number }[] {
  const out: { text: string; at: number; length: number }[] = [];
  for (const m of raw.matchAll(/[^ \t\r\n]+/g)) out.push({ text: decode(m[0]), at: at + m.index, length: m[0].length });
  return out;
}

const ATTRIBUTE = /\s([^\s=/>]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;

function attributesOf(tag: string, at: number): Attribute[] {
  const out: Attribute[] = [];
  for (const m of tag.matchAll(ATTRIBUTE)) {
    const raw = m[2] ?? m[3] ?? "";
    // The value starts after the opening quote.
    const quote = m[0].length - raw.length - 1;
    out.push({ name: m[1]!, raw, at: at + m.index + quote });
  }
  return out;
}

/** Reads a DOCTYPE: whether it has an external part, and the `ID`,
 * `IDREF` and `IDREFS` attributes its internal subset declares. A subset
 * that uses parameter entities may declare more than can be read here,
 * and counts as external. */
export function readDoctype(doctype: string): { declared: Declared; external: boolean } {
  const declared: Declared = new Map();
  const open = subsetStart(doctype);
  const head = open < 0 ? doctype : doctype.slice(0, open);
  let external = /\s(?:SYSTEM|PUBLIC)\s/.test(head);
  if (open < 0) return { declared, external };
  const close = doctype.lastIndexOf("]");
  const subset = doctype.slice(open + 1, close > open ? close : doctype.length).replace(/<!--[\s\S]*?-->|<\?[\s\S]*?\?>/g, " ");
  if (/%[^\s;]+;/.test(subset.replace(/"[^"]*"|'[^']*'/g, ""))) external = true;
  let i = 0;
  while ((i = subset.indexOf("<!ATTLIST", i)) >= 0) {
    // To the `>` that ends the declaration, outside quoted defaults.
    let end = i + 9;
    let quote = "";
    for (; end < subset.length; end++) {
      const c = subset[end]!;
      if (quote) {
        if (c === quote) quote = "";
      } else if (c === '"' || c === "'") quote = c;
      else if (c === ">") break;
    }
    attlist(subset.slice(i + 9, end), declared);
    i = end;
  }
  return { declared, external };
}

/** Where the internal subset's `[` is, outside quoted identifiers. */
function subsetStart(doctype: string): number {
  let quote = "";
  for (let i = 0; i < doctype.length; i++) {
    const c = doctype[i]!;
    if (quote) {
      if (c === quote) quote = "";
    } else if (c === '"' || c === "'") quote = c;
    else if (c === "[") return i;
  }
  return -1;
}

/** The attribute definitions of one `<!ATTLIST element …>`. The first
 * declaration of an attribute binds, as XML 1.0 says. */
function attlist(body: string, declared: Declared) {
  const words = body.match(/"[^"]*"|'[^']*'|\([^)]*\)|[^\s()"']+/g) ?? [];
  const element = words.shift();
  if (!element) return;
  let attrs = declared.get(element);
  if (!attrs) declared.set(element, (attrs = new Map()));
  while (words.length >= 2) {
    const name = words.shift()!;
    const type = words.shift()!;
    if (type === "NOTATION") words.shift();
    const def = words.shift();
    if (def === "#FIXED") words.shift();
    if ((type === "ID" || type === "IDREF" || type === "IDREFS") && !attrs.has(name)) attrs.set(name, type);
  }
}

/** How attribute `attribute` of an element named `element` in namespace
 * `namespace` refers to ids, if it does. */
export function referenceKind(element: string, namespace: string, attribute: string, declared: Declared): ReferenceKind | undefined {
  const type = declared.get(element)?.get(attribute);
  if (type === "IDREF") return "idref";
  if (type === "IDREFS") return "idrefs";
  if (!attribute.includes(":") && POINTER_ATTRIBUTES.has(attribute) && (namespace === TEI_NS || namespace === "")) return "pointer";
  return undefined;
}

/** The namespace a prefix is bound to in the element whose bindings are
 * `scope`. */
function namespaceOf(prefix: string, scope: Map<string, string>): string {
  if (prefix === "xml") return XML_NS;
  return scope.get(prefix) ?? "";
}

/** The namespace of `element`, the name of the start tag `before` ends
 * in (not closed yet, as while typing an attribute's value). */
export function namespaceAt(before: string, element: string): string {
  const scopes: Map<string, string>[] = [new Map()];
  let scope = scopes[0]!;
  for (const t of tokens(before)) {
    if (t.kind === "end") {
      if (scopes.length > 1) scopes.pop();
      scope = scopes[scopes.length - 1]!;
      continue;
    }
    if (t.kind !== "start") continue;
    scope = bindings(attributesOf(t.text, 0), scopes[scopes.length - 1]!);
    // The last tag is the one being typed; the others open scopes.
    if (!t.empty && t.text.endsWith(">")) scopes.push(scope);
  }
  const colon = element.indexOf(":");
  return namespaceOf(colon < 0 ? "" : element.slice(0, colon), scope);
}

/** The namespace bindings of an element with `attributes` inside one
 * with bindings `parent`. */
function bindings(attributes: Attribute[], parent: Map<string, string>): Map<string, string> {
  const scope = new Map(parent);
  for (const a of attributes) {
    if (a.name === "xmlns") scope.set("", decode(a.raw));
    else if (a.name.startsWith("xmlns:")) scope.set(a.name.slice(6), decode(a.raw));
  }
  return scope;
}

/** `persons.xml#p1` as a document and an id; undefined for a pointer
 * with a scheme (`psn:p1`, `https://…#p1`) or an XPointer. */
function outsidePointer(text: string): { document: string; id: string } | undefined {
  const hash = text.indexOf("#");
  if (hash <= 0) return undefined;
  const document = text.slice(0, hash);
  const id = text.slice(hash + 1);
  if (/^[A-Za-z][A-Za-z0-9+.-]*:/.test(document) || !isNcName(id)) return undefined;
  return { document, id };
}

/** The ids and references in `text`, which should be well-formed. */
export function analyse(text: string): Analysis {
  const out: Analysis = { ids: [], plainIds: new Set(), references: [], outside: [], invalid: [], declared: new Map(), externalDtd: false };
  const scopes: Map<string, string>[] = [new Map()];
  let offset = 0;
  for (const t of tokens(text)) {
    const at = offset;
    offset += t.text.length;
    if (t.kind === "other" && t.text.startsWith("<!DOCTYPE")) {
      const { declared, external } = readDoctype(t.text);
      out.declared = declared;
      out.externalDtd = external;
      continue;
    }
    if (t.kind === "end") {
      if (scopes.length > 1) scopes.pop();
      continue;
    }
    if (t.kind !== "start") continue;
    const element = /^<([^\s/>]+)/.exec(t.text)?.[1] ?? "";
    const attributes = attributesOf(t.text, at);
    const scope = bindings(attributes, scopes[scopes.length - 1]!);
    if (!t.empty) scopes.push(scope);
    const colon = element.indexOf(":");
    const namespace = namespaceOf(colon < 0 ? "" : element.slice(0, colon), scope);
    const declared = out.declared.get(element);
    for (const a of attributes) {
      const type = a.name === "xml:id" ? "ID" : declared?.get(a.name);
      if (type === "ID") {
        // IDs are normalized: no spaces around them.
        const value = decode(a.raw).trim();
        const lead = a.raw.length - a.raw.trimStart().length;
        const def = { id: value, element, at: a.at + lead, length: Math.max(a.raw.trim().length, 1), dtd: a.name !== "xml:id" };
        if (isNcName(value)) out.ids.push(def);
        else out.invalid.push(def);
        continue;
      }
      if (a.name === "id" && namespace !== TEI_NS) out.plainIds.add(decode(a.raw).trim());
      const kind = referenceKind(element, namespace, a.name, out.declared);
      if (!kind) continue;
      const values = parts(a.raw, a.at);
      if (kind === "idref" && values.length > 1) {
        out.invalid.push({ id: decode(a.raw).trim(), element, at: a.at, length: a.raw.length, dtd: true });
        continue;
      }
      for (const p of values) {
        if (kind !== "pointer") out.references.push({ kind, id: p.text, at: p.at, length: p.length });
        // Only `#name`: other forms point outside the document or use
        // schemes this check does not read.
        else if (p.text.startsWith("#") && isNcName(p.text.slice(1))) out.references.push({ kind, id: p.text.slice(1), at: p.at + 1, length: p.length - 1 });
        else {
          const o = outsidePointer(p.text);
          if (o) out.outside.push({ ...o, at: p.at, length: p.length });
        }
      }
    }
  }
  return out;
}

/** Turns offsets in `text` into lines and columns. */
function positions(text: string): (offset: number) => { line: number; column: number } {
  const starts = [0];
  for (let i = text.indexOf("\n"); i >= 0; i = text.indexOf("\n", i + 1)) starts.push(i + 1);
  return (offset) => {
    let lo = 0;
    let hi = starts.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (starts[mid]! <= offset) lo = mid;
      else hi = mid - 1;
    }
    return { line: lo + 1, column: offset - starts[lo]! + 1 };
  };
}

/** The problems about TEI pointers, which no schema check covers. */
const pointerProblems = new WeakSet<Problem>();
/** The problems about attributes the DTD declares, which the server's DTD
 * validation reports itself. */
const dtdProblems = new WeakSet<Problem>();

/** What `mergeProblems` needs to know of a reference problem: whether it
 * is about a TEI pointer, or about an attribute the DTD declares. Kept
 * with the problem when it is copied, as from a worker. */
export interface ReferenceKinds {
  pointer?: boolean;
  dtd?: boolean;
}

/** The kinds of the reference problem `p`, to copy it with. */
export function referenceKinds(p: Problem): ReferenceKinds {
  return { pointer: pointerProblems.has(p) || undefined, dtd: dtdProblems.has(p) || undefined };
}

/** Marks a copy of a reference problem with the kinds of its original. */
export function markReference(p: Problem, kinds: ReferenceKinds): Problem {
  if (kinds.pointer) pointerProblems.add(p);
  if (kinds.dtd) dtdProblems.add(p);
  return p;
}

/** Problems with the ids and references in `text`, in document order. */
export function checkReferences(text: string): Problem[] {
  const a = analyse(text);
  const where = positions(text);
  const problems: (Problem & { at: number })[] = [];
  const add = (severity: Problem["severity"], message: string, at: number, length: number, dtd = false) => {
    const p = { severity, message, source: "references" as const, length, at, ...where(at) };
    problems.push(p);
    if (dtd) dtdProblems.add(p);
  };
  const first = new Map<string, IdDefinition>();
  for (const d of a.ids) {
    const before = first.get(d.id);
    if (before) add("error", `The id "${d.id}" is used twice: <${before.element}> on line ${where(before.at).line} has it already.`, d.at, d.length, !!d.dtd && !!before.dtd);
    else first.set(d.id, d);
  }
  for (const d of a.invalid) {
    if (!d.id) add("error", `<${d.element}> has an empty id.`, d.at, d.length, d.dtd);
    else if (/\s/.test(d.id)) add("error", `"${d.id}" is several values, but this attribute takes one id.`, d.at, d.length, d.dtd);
    else add("error", `"${d.id}" cannot be an id: an id starts with a letter or "_" and has no spaces or ":".`, d.at, d.length, d.dtd);
  }
  for (const r of a.references) {
    if (first.has(r.id)) continue;
    if (r.kind === "pointer") {
      // Documents that do not use xml:id often give elements a plain id.
      if (a.plainIds.has(r.id)) continue;
      add("warning", `Nothing in this document has xml:id "${r.id}".`, r.at, r.length);
      pointerProblems.add(problems[problems.length - 1]!);
    } else if (a.externalDtd && a.plainIds.has(r.id)) continue;
    else add(a.externalDtd ? "warning" : "error", `No element has the id "${r.id}".${a.externalDtd ? " The external DTD may declare it; Studio does not read it." : ""}`, r.at, r.length, true);
  }
  problems.sort((x, y) => x.at - y.at);
  for (const p of problems) delete (p as Partial<typeof p>).at;
  return problems;
}

/** The schema check's problems with the reference checks' problems, in
 * document order, without the ones the server's check already covers.
 * `languages` are the schema languages the server checked in (protocol
 * 1.7; empty from an older server or with no schema):
 * - with `dtd`, the server's DTD validation checks every attribute the
 *   DTD declares `ID`, `IDREF` or `IDREFS`, external subset included, so
 *   Studio's findings about them are left out;
 * - an XSD `cvc-id` error leaves out Studio's id findings on its line.
 * RELAX NG checks only the form of ID and IDREF values, not their
 * targets, and TEI pointers are URIs to every schema language, so those
 * findings stay. */
export function mergeProblems(schema: Problem[], references: Problem[], languages: readonly string[] = []): Problem[] {
  const idLines = new Set(schema.filter((p) => /^cvc-id\.\d/.test(p.constraint ?? "")).map((p) => p.line));
  const dtd = languages.includes("dtd");
  const kept = references.filter((p) => pointerProblems.has(p) || !((dtd && dtdProblems.has(p)) || idLines.has(p.line)));
  return [...schema, ...kept].sort((x, y) => x.line - y.line || x.column - y.column);
}
