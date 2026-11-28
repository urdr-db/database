/**
 * Exports as plain files (`urdr export`, work package PR-04, decision
 * `xml-export`), as the Rust client has them (`Client::export`): the names
 * an export gives files, and the manifest it writes last. The same code
 * serves Node.js, which writes the folder (`exportPath` in `node.ts`),
 * browsers, which write it where they can ({@link exportTo}), and imports
 * in browsers, which read an export's folder back.
 */

import type { Client, CollectionIndexes, FullTextIndex, RangeIndex, RangeKeyType } from "./client.js";
import { LIST_IN_TRANSACTION_MINOR, TRANSACTIONS_MINOR } from "./frame.js";

/** The manifest an export writes into its folder, last. */
export const MANIFEST_NAME = "urdr-export.json";

/** What the manifest's `format` field holds. */
export const MANIFEST_FORMAT = "urdr-export";

/** The manifest version this client writes and reads. */
export const MANIFEST_VERSION = 1;

/** Longest file or folder name written, in bytes. */
export const MAX_FILE_NAME = 255;

/** Device names Windows reserves in every folder. */
const WINDOWS_RESERVED = [
  "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
  "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9", "conin$",
  "conout$",
];

const utf8 = new TextEncoder();

const hex = (s: string) =>
  [...utf8.encode(s)].map((b) => `%${b.toString(16).toUpperCase().padStart(2, "0")}`).join("");

/**
 * The file or folder name an export writes for the stored name `name` (one
 * segment), as the Rust client's `export_file_name` gives it. Most names
 * stay as they are. These become `%XX`: `%`, control characters and
 * `\ : * ? " < > |`; a leading `.`, a trailing `.` or space; the first
 * letter of a name Windows reserves (`con`, `nul.xml`); and at the top of
 * an export (`top`) the first letter of a name starting with
 * {@link MANIFEST_NAME}. The manifest records every stored name, so nothing
 * has to be decoded.
 */
export function exportFileName(name: string, top: boolean): string {
  const stem = (name.split(".")[0] ?? "").toLowerCase();
  const firstEscaped = WINDOWS_RESERVED.includes(stem) || (top && name.toLowerCase().startsWith(MANIFEST_NAME));
  let out = "";
  let i = 0;
  const last = name.length - 1;
  for (const c of name) {
    const code = c.codePointAt(0)!;
    const escape =
      (i === 0 && firstEscaped) ||
      (c === "." && (i === 0 || i === last)) ||
      (c === " " && i === last) ||
      code < 0x20 ||
      code === 0x7f ||
      '%\\:*?"<>|'.includes(c);
    out += escape ? hex(c) : c;
    i += c.length;
  }
  return out;
}

/** `name` cut so that it and `suffix` fit in {@link MAX_FILE_NAME} bytes of
 * UTF-8, without splitting a character or a `%XX` escape. */
export function shortenedFileName(name: string, suffix: string): string {
  const room = MAX_FILE_NAME - utf8.encode(suffix).length;
  let out = "";
  let bytes = 0;
  const chars = [...name];
  for (let i = 0; i < chars.length; i++) {
    const unit = chars[i] === "%" ? chars.slice(i, i + 3).join("") : chars[i]!;
    const len = utf8.encode(unit).length;
    if (bytes + len > room) break;
    out += unit;
    bytes += len;
    if (chars[i] === "%") i += 2;
  }
  return out + suffix;
}

/** A collection or resource an export's manifest lists. */
export interface ManifestEntry {
  /** Its stored path, relative to the exported collection. */
  path: string;
  /** Its file or folder, relative to the export's folder, `/` between parts. */
  file: string;
  /** For a resource: an XML document or a binary resource. */
  kind?: "xml" | "binary";
  /** For a resource: its size in bytes. */
  size?: number;
}

/** A full-text index as a manifest writes it: `ListIndexes`'s fields. */
export interface ManifestFullTextIndex {
  name: string;
  units: string[];
  inline: string[];
  replace_inline: boolean;
  skip: string[];
  language: string;
  no_latin_rules: boolean;
  lemmas: boolean;
}

/** A range index as a manifest writes it; `type` as the protocol names it
 * (`date_time` for {@link RangeKeyType} `dateTime`). */
export interface ManifestRangeIndex {
  name: string;
  target: string;
  fields: { expr: string; type: string; collation: string }[];
}

/**
 * The index settings of one collection in a manifest, as the Rust client
 * writes them: only collections whose settings differ from a new
 * collection's.
 */
export interface ManifestIndexes {
  /** Its stored path, relative to the exported collection; `""` for the
   * exported collection itself. */
  collection: string;
  /** Whether it keeps a value index; false when that was turned off. */
  value_index: boolean;
  full_text: ManifestFullTextIndex[];
  range: ManifestRangeIndex[];
}

const keyTypeToManifest = (t: RangeKeyType) => (t === "dateTime" ? "date_time" : t);
const KEY_TYPES: RangeKeyType[] = ["string", "integer", "decimal", "double", "date", "dateTime", "boolean"];
const keyTypeFromManifest = (t: string) => KEY_TYPES.find((k) => keyTypeToManifest(k) === t);

/** One collection's indexes as a manifest writes them. */
export function manifestIndexes(c: CollectionIndexes, relative: string): ManifestIndexes {
  return {
    collection: relative,
    value_index: c.valueIndex,
    full_text: c.fullText.map((f) => ({
      name: f.name,
      units: [...f.units],
      inline: [...(f.inline ?? [])],
      replace_inline: f.replaceInline ?? false,
      skip: [...(f.skip ?? [])],
      language: f.language ?? "",
      no_latin_rules: f.noLatinRules ?? false,
      lemmas: f.lemmas ?? false,
    })),
    range: c.range.map((r) => ({
      name: r.name,
      target: r.target,
      fields: r.fields.map((k) => ({ expr: k.expr, type: keyTypeToManifest(k.type), collation: k.collation ?? "" })),
    })),
  };
}

/**
 * The index settings an export of `collection` keeps (all collections for
 * `""`), from {@link Client.listIndexes} of its database: paths relative
 * to `collection`, and only collections with a full-text or range index
 * or the value index turned off, as the Rust client keeps them.
 */
export function exportedIndexes(all: CollectionIndexes[], collection: string): ManifestIndexes[] {
  const out: ManifestIndexes[] = [];
  for (const c of all) {
    let relative: string;
    if (collection === "") relative = c.collection;
    else if (c.collection === collection) relative = "";
    else if (c.collection.startsWith(`${collection}/`)) relative = c.collection.slice(collection.length + 1);
    else continue;
    if (c.valueIndex && c.fullText.length === 0 && c.range.length === 0) continue;
    out.push(manifestIndexes(c, relative));
  }
  return out;
}

/** A manifest's full-text index, as {@link Client.createFullTextIndex} takes it. */
export function fullTextFromManifest(f: ManifestFullTextIndex): FullTextIndex {
  return {
    units: f.units,
    inline: f.inline,
    replaceInline: f.replace_inline,
    skip: f.skip,
    language: f.language as FullTextIndex["language"],
    noLatinRules: f.no_latin_rules,
    lemmas: f.lemmas,
  };
}

/** A manifest's range index, as {@link Client.createRangeIndex} takes it. */
export function rangeFromManifest(r: ManifestRangeIndex): RangeIndex {
  return {
    target: r.target,
    fields: r.fields.map((k) => ({
      expr: k.expr,
      type: keyTypeFromManifest(k.type) ?? "string",
      ...(k.collation ? { collation: k.collation } : {}),
    })),
  };
}

/** What an export's manifest holds. */
export interface Manifest {
  format: typeof MANIFEST_FORMAT;
  version: number;
  /** The database exported. */
  database: string;
  /** The collection exported, `""` for the whole database. */
  collection: string;
  /** When the export began, such as `2026-11-28T11:45:00Z`. */
  taken: string;
  /** The server's version. */
  server: string;
  /** Whether everything was read at one moment (protocol 1.18). */
  one_moment: boolean;
  /** The collections, each before those inside it. */
  collections: ManifestEntry[];
  /** The resources. */
  resources: ManifestEntry[];
  /** The collections' index settings, where they differ from a new
   * collection's, in path order. */
  indexes: ManifestIndexes[];
}

const storedRelative = (p: string) =>
  p !== "" && p.split("/").every((s) => s !== "" && s !== "." && s !== "..");

/** A file path no export writes outside its folder: no `\` or `:` either. */
const safeRelative = (p: string) => storedRelative(p) && !/[\\:]/.test(p);

/**
 * Reads an export's manifest from its text, as the Rust client's
 * `read_manifest` does: `undefined` when the text is not an export's
 * manifest (not JSON, or no `"format": "urdr-export"`), so a file of that
 * name that is someone's own is imported as any other. Throws if it is a
 * manifest of another version than {@link MANIFEST_VERSION}, or names a
 * file outside the folder.
 */
export function parseManifest(text: string): Manifest | undefined {
  let v: Record<string, unknown>;
  try {
    v = JSON.parse(text) as Record<string, unknown>;
  } catch {
    return undefined;
  }
  if (typeof v !== "object" || v === null || v.format !== MANIFEST_FORMAT) return undefined;
  if (v.version !== MANIFEST_VERSION) {
    throw new Error(
      `${MANIFEST_NAME}: written by a newer build (manifest version ${String(v.version)}); this client reads version ${MANIFEST_VERSION}`,
    );
  }
  const list = (key: string, what: string, resource: boolean): ManifestEntry[] =>
    ((v[key] as unknown[] | undefined) ?? []).map((raw) => {
      const e = raw as Record<string, unknown>;
      if (typeof e.path !== "string" || typeof e.file !== "string") {
        throw new Error(`${MANIFEST_NAME}: a ${what} without its path or file`);
      }
      if (!storedRelative(e.path) || !safeRelative(e.file)) {
        throw new Error(`${MANIFEST_NAME}: ${what} ${JSON.stringify(e.path)} in ${JSON.stringify(e.file)} is not inside the export`);
      }
      if (resource && e.kind !== "xml" && e.kind !== "binary") {
        throw new Error(`${MANIFEST_NAME}: resource ${JSON.stringify(e.path)} has no kind xml or binary`);
      }
      return resource
        ? { path: e.path, file: e.file, kind: e.kind as "xml" | "binary", size: Number(e.size ?? 0) }
        : { path: e.path, file: e.file };
    });
  return {
    format: MANIFEST_FORMAT,
    version: MANIFEST_VERSION,
    database: typeof v.database === "string" ? v.database : "",
    collection: typeof v.collection === "string" ? v.collection : "",
    taken: typeof v.taken === "string" ? v.taken : "",
    server: typeof v.server === "string" ? v.server : "",
    one_moment: v.one_moment === true,
    collections: list("collections", "collection", false),
    resources: list("resources", "resource", true),
    indexes: ((v.indexes as unknown[] | undefined) ?? []).map((raw) => {
      const i = indexesFrom(raw);
      if (!i) throw new Error(`${MANIFEST_NAME}: the index settings ${JSON.stringify(raw)} are not complete`);
      if (i.collection !== "" && !storedRelative(i.collection)) {
        throw new Error(`${MANIFEST_NAME}: indexes of ${JSON.stringify(i.collection)}, which is not inside the export`);
      }
      return i;
    }),
  };
}

/** One collection's index settings from a manifest, as the Rust client's
 * reader takes them; `undefined` if a part is missing or of the wrong type. */
function indexesFrom(raw: unknown): ManifestIndexes | undefined {
  if (typeof raw !== "object" || raw === null) return undefined;
  const v = raw as Record<string, unknown>;
  const text = (o: Record<string, unknown>, key: string, fallback?: string) =>
    typeof o[key] === "string" ? (o[key] as string) : o[key] === undefined ? fallback : undefined;
  const texts = (o: Record<string, unknown>, key: string) =>
    o[key] === undefined
      ? []
      : Array.isArray(o[key]) && (o[key] as unknown[]).every((s) => typeof s === "string")
        ? [...(o[key] as string[])]
        : undefined;
  const flag = (o: Record<string, unknown>, key: string, fallback = false) =>
    typeof o[key] === "boolean" ? (o[key] as boolean) : o[key] === undefined ? fallback : undefined;
  const list = (o: Record<string, unknown>, key: string) =>
    o[key] === undefined ? [] : Array.isArray(o[key]) ? (o[key] as Record<string, unknown>[]) : undefined;
  const collection = text(v, "collection");
  const valueIndex = flag(v, "value_index", true);
  const fullTexts = list(v, "full_text");
  const ranges = list(v, "range");
  if (collection === undefined || valueIndex === undefined || !fullTexts || !ranges) return undefined;
  const full_text: ManifestFullTextIndex[] = [];
  for (const f of fullTexts) {
    if (typeof f !== "object" || f === null) return undefined;
    const name = text(f, "name");
    const units = texts(f, "units");
    const inline = texts(f, "inline");
    const skip = texts(f, "skip");
    const replace_inline = flag(f, "replace_inline");
    const no_latin_rules = flag(f, "no_latin_rules");
    const lemmas = flag(f, "lemmas");
    const language = text(f, "language", "");
    if (name === undefined || !units || !inline || !skip || language === undefined) return undefined;
    if (replace_inline === undefined || no_latin_rules === undefined || lemmas === undefined) return undefined;
    full_text.push({ name, units, inline, replace_inline, skip, language, no_latin_rules, lemmas });
  }
  const range: ManifestRangeIndex[] = [];
  for (const r of ranges) {
    if (typeof r !== "object" || r === null) return undefined;
    const name = text(r, "name");
    const target = text(r, "target");
    const keys = list(r, "fields");
    if (name === undefined || target === undefined || !keys) return undefined;
    const fields: ManifestRangeIndex["fields"] = [];
    for (const k of keys) {
      if (typeof k !== "object" || k === null) return undefined;
      const expr = text(k, "expr");
      const type = text(k, "type");
      const collation = text(k, "collation", "");
      if (expr === undefined || type === undefined || !keyTypeFromManifest(type) || collation === undefined) {
        return undefined;
      }
      fields.push({ expr, type, collation });
    }
    range.push({ name, target, fields });
  }
  return { collection, value_index: valueIndex, full_text, range };
}

/** What an export did, as the Rust client's `ExportReport` says it. */
export interface ExportReport {
  /** The folder written. */
  folder: string;
  /** XML documents written. */
  documents: number;
  /** Binary resources written. */
  binaries: number;
  /** Folders written for collections, the exported one not counted. */
  collections: number;
  /** Bytes written, the manifest not counted. */
  bytes: number;
  /** Whether everything was read at one moment (protocol 1.18). */
  oneMoment: boolean;
  /** Collections and resources whose folder or file name differs from
   * their stored name ({@link exportFileName}): stored path and file. */
  renamed: { path: string; file: string }[];
  /** Resources listed but gone when read; only without {@link oneMoment}. */
  missed: string[];
  /** Full-text and range indexes the manifest declares, for an import to
   * declare again. */
  indexes: number;
}

/**
 * Where {@link exportTo} writes an export: a folder on disk, a folder a
 * browser was given, or a zip archive. Paths are relative to the export's
 * folder, with `/` between parts.
 */
export interface ExportSink {
  /** What the report names as the folder written. */
  name: string;
  /** Whether `path` is taken already. */
  exists(path: string): Promise<boolean>;
  /** Makes folder `path`; false if it exists already. */
  folder(path: string): Promise<boolean>;
  /** Writes new file `path`; false if it exists already. */
  file(path: string, data: Uint8Array): Promise<boolean>;
  /** Writes {@link MANIFEST_NAME}, last, once everything else is written. */
  manifest(text: string): Promise<void>;
}

/** Rejects unless the server can export: it needs transactions (protocol 1.2). */
export function checkExport(client: Client): void {
  const version = client.welcome?.version;
  const minor = version?.major === 1 ? version.minor : 0;
  if (minor < TRANSACTIONS_MINOR) throw new Error(`this server cannot export: it needs protocol 1.${TRANSACTIONS_MINOR}`);
}

/** The error for a file or folder the sink has already: two stored names
 * it takes as one, as the Rust client says it. */
function clash(stored: string, file: string): Error {
  return new Error(
    `${stored}: ${file} exists already, written for another name. This file system takes names that differ only in case, or in how accents are written, as one name, so the export stopped. Export to a disk that tells them apart (most Linux file systems do), or rename one of the two`,
  );
}

const joinPath = (a: string, b: string) => (a ? `${a}/${b}` : b);

/**
 * Exports `collection` of `database`, or the whole database for an empty
 * `collection`, into `sink`, as `urdr export` does (decision `xml-export`):
 * each collection a folder, each XML document a file with its bytes exactly
 * as stored, each binary resource a file with its bytes, names files cannot
 * hold written another way ({@link exportFileName}), and last
 * {@link MANIFEST_NAME}. Everything is read in one transaction, so the
 * export shows the database at one moment (protocol 1.18;
 * {@link ExportReport.oneMoment} says whether it could). Rejects at the
 * first error, and writes no manifest then. `exportPath` in the Node.js
 * entry point writes a folder on disk with it.
 */
export async function exportTo(
  client: Client,
  database: string,
  collection: string,
  sink: ExportSink,
): Promise<ExportReport> {
  checkExport(client);
  collection = collection.replace(/^\/+|\/+$/g, "");
  const version = client.welcome?.version;
  const minor = version?.major === 1 ? version.minor : 0;
  const oneMoment = minor >= LIST_IN_TRANSACTION_MINOR;
  const taken = new Date().toISOString().replace(/\.\d+Z$/, "Z");
  // The index declarations, read just before the transaction begins:
  // listing them is not a step of one.
  const indexes = exportedIndexes(await client.listIndexes(database, ""), collection);
  const report: ExportReport = {
    folder: sink.name,
    documents: 0,
    binaries: 0,
    collections: 0,
    bytes: 0,
    oneMoment,
    renamed: [],
    missed: [],
    indexes: indexes.reduce((n, i) => n + i.full_text.length + i.range.length, 0),
  };
  const collections: ManifestEntry[] = [];
  const resources: ManifestEntry[] = [];
  const tx = await client.begin(database);
  try {
    const list = (path: string) => (oneMoment ? tx.listCollection(path) : client.listCollection(database, path));
    // Collections to visit: stored path, path inside the export, folder.
    const pending: [string, string, string][] = [[collection, "", ""]];
    while (pending.length > 0) {
      const [stored, relative, file] = pending.pop()!;
      const listing = await list(stored);
      const top = relative === "";
      let cut = 0;
      const nameFor = async (name: string) => {
        const full = exportFileName(name, top);
        if (utf8.encode(full).length <= MAX_FILE_NAME) return full;
        for (;;) {
          const candidate = shortenedFileName(full, `%~${++cut}`);
          if (!(await sink.exists(joinPath(file, candidate)))) return candidate;
        }
      };
      for (const r of listing.resources) {
        const path = joinPath(relative, r.name);
        const name = await nameFor(r.name);
        const filePath = joinPath(file, name);
        let got;
        try {
          got = await tx.retrieve(`${stored}/${r.name}`);
        } catch (e) {
          // Deleted since it was listed: only when listing and reading are
          // not one moment.
          if (!oneMoment && (e as { code?: string }).code === "urdr:RES0001") {
            report.missed.push(path);
            continue;
          }
          throw e;
        }
        if (!(await sink.file(filePath, got.data))) throw clash(path, filePath);
        const binary = got.kind === "binary";
        if (binary) report.binaries++;
        else report.documents++;
        report.bytes += got.data.byteLength;
        if (name !== r.name) report.renamed.push({ path, file: filePath });
        resources.push({ path, file: filePath, kind: binary ? "binary" : "xml", size: got.data.byteLength });
      }
      const subs: [string, string, string][] = [];
      for (const child of listing.collections) {
        const name = child.slice(child.lastIndexOf("/") + 1);
        const path = joinPath(relative, name);
        const dirName = await nameFor(name);
        const dirFile = joinPath(file, dirName);
        if (!(await sink.folder(dirFile))) throw clash(path, dirFile);
        report.collections++;
        if (dirName !== name) report.renamed.push({ path, file: dirFile });
        collections.push({ path, file: dirFile });
        subs.push([child, path, dirFile]);
      }
      pending.push(...subs.reverse());
    }
  } finally {
    // The transaction only read; ending it lets compaction and backups run.
    await tx.rollback();
  }
  const manifest = {
    format: MANIFEST_FORMAT,
    version: MANIFEST_VERSION,
    database,
    collection,
    taken,
    server: client.welcome?.serverVersion ?? "",
    one_moment: oneMoment,
    collections,
    resources,
    indexes,
  };
  await sink.manifest(JSON.stringify(manifest, null, 2) + "\n");
  return report;
}
