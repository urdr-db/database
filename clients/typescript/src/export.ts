/**
 * Exports as plain files (`urdr export`, work package PR-04, decision
 * `xml-export`), as the Rust client has them (`Client::export`): the names
 * an export gives files, and the manifest it writes last. The same code
 * serves Node.js, which writes the folder (`exportPath` in `node.ts`), and
 * imports in browsers, which read an export's folder back.
 */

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
  };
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
}
