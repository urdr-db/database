/**
 * Bulk import of a folder tree (`urdr import`, P1-20), as the Rust client
 * has it (`Client::import`). The client takes the files as a list, so the
 * same code serves Node.js, which reads a folder from disk (`importFolder`
 * in `node.ts`), and browsers, which get one from a folder picker or a drop.
 */
import { ConnectionClosedError, UrdrError } from "./errors.js";
import {
  MANIFEST_NAME,
  fullTextFromManifest,
  manifestIndexes,
  parseManifest,
  rangeFromManifest,
  type Manifest,
  type ManifestIndexes,
} from "./export.js";
import type { CollectionIndexes, FullTextIndex, RangeIndex } from "./client.js";
import type { v1 } from "./frame.js";

/**
 * An import compacts the database at its end once it stored at least this
 * much XML, in `"auto"` mode (decision 78).
 */
export const COMPACT_AFTER_IMPORT_BYTES = 16 * 1024 * 1024;

/**
 * An import defers the value index once the XML files it is given hold at
 * least this much, in `"auto"` mode (decision `bulk-import`).
 */
export const BULK_IMPORT_BYTES = 16 * 1024 * 1024;

/** Stores an import keeps unanswered: while the server stores one document,
 * the next is on its way and being parsed. */
const IN_FLIGHT = 2;

/** One entry of a folder tree to import. */
export type ImportEntry =
  | {
      kind?: "file";
      /** Path inside the folder, with `/` between its parts: `1750/a.xml`. */
      path: string;
      /** Size in bytes, read before the import starts to choose bulk mode. */
      size: number;
      /** The file's bytes, read when it is its turn. */
      read(): Promise<Uint8Array>;
    }
  | {
      /** A folder, which becomes a collection even if it holds no files.
       * Folders that hold files need no entry of their own. */
      kind: "folder";
      path: string;
    }
  | {
      /** Something the import does not follow, such as a symbolic link:
       * listed in {@link ImportReport.skipped}. */
      kind: "skip";
      path: string;
    };

/** How an import runs. */
export interface ImportOptions {
  /**
   * Whether to compact the database at the end: `"auto"` (the default)
   * when the import stored at least {@link COMPACT_AFTER_IMPORT_BYTES}, and
   * not at all if the user may not; `"always"`, an error if the user may
   * not; or `"never"`.
   */
  compaction?: "auto" | "always" | "never";
  /**
   * Whether to defer the value index of the collections the import fills
   * and build it once at the end: `"auto"` (the default) when the XML files
   * hold at least {@link BULK_IMPORT_BYTES}, `"always"` or `"never"`.
   */
  bulk?: "auto" | "always" | "never";
  /**
   * How a file is stored, by its path inside the folder: `"xml"` as an XML
   * document, `"binary"` byte for byte (decision `binary-store`), or
   * `"skip"` to leave it out and list it in {@link ImportReport.skipped}.
   * By default {@link importKind}, as `urdr import` does, with
   * {@link ImportOptions.all}.
   */
  kind?(path: string): "xml" | "binary" | "skip";
  /**
   * Store every other file too (images, PDFs, CSS, ...), byte for byte as
   * a binary resource, as `urdr import --all` does (decision
   * `import-all-files`). Hidden files and folders (names starting with
   * `.`), `Thumbs.db` and `desktop.ini` are still skipped. Without it, only
   * XML documents, schemas, stylesheets and query files are stored. Not
   * used when {@link ImportOptions.kind} is given.
   */
  all?: boolean;
  /**
   * For an export's folder: leave out the index settings its manifest
   * lists, as `urdr import --no-indexes` does. Without it, they are
   * declared again once the documents are stored, which needs `manage` on
   * the collections; an index of the same name the collection has
   * already, declared otherwise, rejects the import before anything is
   * stored.
   */
  skipIndexes?: boolean;
  /** Told after each file is stored or fails. */
  onProgress?(progress: ImportProgress): void;
  /** Stops the import before the next file; the promise rejects with the
   * signal's reason. Documents already stored stay. */
  signal?: AbortSignal;
}

/** How far an import has come. */
export interface ImportProgress {
  /** Files to store in all. */
  total: number;
  /** Documents stored so far. */
  stored: number;
  /** Files that failed so far. */
  failed: number;
  /** The file just stored or failed. */
  path: string;
}

/** What an import did. */
export interface ImportReport {
  /** Documents stored. */
  stored: number;
  /** Bytes stored. */
  bytes: number;
  /** Collections created for folders (ones that existed are reused). */
  collections: number;
  /** Files left out because {@link ImportOptions.kind} said so (by default,
   * files of other types than XML, schemas, stylesheets and query files),
   * hidden folders with {@link ImportOptions.all}, the `__contents__.xml`
   * descriptors of an eXist-db backup ({@link isExistContents}), and
   * entries of kind `"skip"`, such as symbolic links. */
  skipped: string[];
  /** Files and folders that could not be imported, and why. The import
   * goes on after each of these. Paths are inside the folder; the
   * collection imported into is `""`. */
  failed: { path: string; error: Error }[];
  /** Whether it deferred the value index of the collections it filled and
   * built it at the end (bulk import mode). */
  bulk: boolean;
  /**
   * Whether, in bulk import mode, the build at the end was left to the
   * server because the user may not build it: that needs `manage` on the
   * database. The server builds it once the database has been idle for
   * five minutes, or when it next opens; queries give the same answers
   * meanwhile, more slowly.
   */
  buildLeftToServer: boolean;
  /** What the compaction at the end did, if one ran. */
  compacted?: v1.DatabaseCompacted;
  /** Full-text and range indexes declared from an export's manifest. One
   * the collection had already, declared the same, is not counted. */
  indexes: number;
}

/** What the import needs of a client. */
export interface ImportTarget {
  createCollection(database: string, path: string): Promise<void>;
  listCollection(database: string, path: string): Promise<{ collections: string[] }>;
  deferValueIndex(database: string, collection: string): Promise<void>;
  storeDocument(database: string, path: string, content: Uint8Array, options: { mode: "upsert" }): Promise<string>;
  storeBinary(database: string, path: string, content: Uint8Array, options: { mode: "upsert" }): Promise<string>;
  buildValueIndexes(database: string, collection: string): Promise<void>;
  compactDatabase(name: string): Promise<v1.DatabaseCompacted>;
  listIndexes(database: string, collection: string): Promise<CollectionIndexes[]>;
  createFullTextIndex(database: string, collection: string, name: string, index: FullTextIndex): Promise<void>;
  createRangeIndex(database: string, collection: string, name: string, index: RangeIndex): Promise<void>;
  setValueIndex(database: string, collection: string, on: boolean): Promise<void>;
}

/** Whether an error ends the import: the connection is unusable, rather
 * than one file or folder being refused. */
function endsImport(e: unknown): boolean {
  if (e instanceof UrdrError) return e.fatal;
  return e instanceof ConnectionClosedError;
}

/**
 * Files an import stores as XML documents, by extension: XML documents,
 * schemas (XSD, RELAX NG, Schematron) and XSLT stylesheets.
 */
export const IMPORT_XML_EXTENSIONS = ["xml", "xsd", "rng", "sch", "xsl", "xslt"] as const;

/**
 * Files an import stores byte for byte as binary resources, by extension:
 * XQuery and XPath files (decision `binary-store`; needs protocol 1.6).
 */
export const IMPORT_BINARY_EXTENSIONS = ["xq", "xqy", "xquery", "xql", "xqm", "xpath", "xp"] as const;

/**
 * How an import stores a file by default, by its name's extension, case
 * ignored: see {@link IMPORT_XML_EXTENSIONS} and
 * {@link IMPORT_BINARY_EXTENSIONS}. Other files are skipped, unless
 * `options.all` is set: then they are stored as binary, except hidden ones
 * (a name starting with `.`) and `Thumbs.db` and `desktop.ini`. The Rust
 * client's `import_kind_with` gives the same answers.
 */
export function importKind(path: string, options: { all?: boolean } = {}): "xml" | "binary" | "skip" {
  const name = path.slice(path.lastIndexOf("/") + 1);
  const dot = name.lastIndexOf(".");
  const ext = dot >= 0 ? name.slice(dot + 1).toLowerCase() : "";
  if ((IMPORT_XML_EXTENSIONS as readonly string[]).includes(ext)) return "xml";
  if ((IMPORT_BINARY_EXTENSIONS as readonly string[]).includes(ext)) return "binary";
  if (!options.all || name.startsWith(".") || OS_LITTER.includes(name.toLowerCase())) return "skip";
  return "binary";
}

/** Files Windows leaves in folders, never part of the content. */
const OS_LITTER = ["thumbs.db", "desktop.ini"];

/** The namespace of eXist-db's backup descriptors. */
const EXIST_NAMESPACE = "http://exist.sourceforge.net/NS/exist";

/**
 * Whether a file is the descriptor eXist-db writes into each folder of a
 * backup: named `__contents__.xml`, with eXist-db's namespace in its first
 * kilobyte. It lists the collection's resources for eXist-db's restore and
 * is not content, so an import skips it (decision `import-all-files`).
 */
export function isExistContents(path: string, data: Uint8Array): boolean {
  if (path.slice(path.lastIndexOf("/") + 1) !== "__contents__.xml") return false;
  return new TextDecoder().decode(data.subarray(0, 1024)).includes(EXIST_NAMESPACE);
}
const code = (e: unknown) => (e instanceof UrdrError ? e.code : undefined);
const asError = (e: unknown) => (e instanceof Error ? e : new Error(String(e)));

/** A folder of the tree: its files and sub-folders by name. */
interface Folder {
  files: Map<string, { path: string; size: number; binary: boolean; read(): Promise<Uint8Array> }>;
  folders: Map<string, Folder>;
}

const folder = (): Folder => ({ files: new Map(), folders: new Map() });

/**
 * Imports `entries` into `collection` of `database`: see
 * {@link Client.importFiles}.
 */
export async function importEntries(
  client: ImportTarget,
  database: string,
  collection: string,
  entries: Iterable<ImportEntry>,
  options: ImportOptions = {},
): Promise<ImportReport> {
  const { compaction = "auto", bulk = "auto", onProgress, signal } = options;
  let { all = false } = options;
  let kind = options.kind ?? ((path: string) => importKind(path, { all }));
  collection = collection.replace(/^\/+|\/+$/g, "");
  // A folder an export wrote is imported as its manifest lists it
  // (decision `xml-export`).
  const listed = [...entries];
  const manifestEntry = listed.find((e) => e.kind !== "folder" && e.kind !== "skip" && e.path === MANIFEST_NAME);
  let missing: { path: string; error: Error }[] = [];
  const manifest =
    manifestEntry && manifestEntry.kind !== "folder" && manifestEntry.kind !== "skip"
      ? parseManifest(new TextDecoder().decode(await manifestEntry.read()))
      : undefined;
  if (manifest) {
    const remapped = fromManifest(manifest, listed);
    entries = remapped.entries;
    missing = remapped.missing;
    kind = (path: string) => remapped.kinds.get(path) ?? "skip";
    all = false;
  } else {
    entries = listed;
  }
  const report: ImportReport = {
    stored: 0,
    bytes: 0,
    collections: 0,
    skipped: [],
    failed: [],
    bulk: false,
    buildLeftToServer: false,
    indexes: 0,
  };

  // The tree, from the entries' paths.
  const root = folder();
  let xmlBytes = 0;
  let total = 0;
  // With `all`, hidden folders are skipped, each listed once, as the Rust
  // client lists them.
  const hiddenFolders = new Set<string>();
  for (const entry of entries) {
    const parts = entry.path.split("/").filter((p) => p !== "");
    if (parts.length === 0 || parts.some((p) => p === "." || p === "..")) {
      report.failed.push({ path: entry.path, error: new Error("not a path inside the folder") });
      continue;
    }
    if (all && !options.kind) {
      const folderParts = entry.kind === "folder" ? parts.length : parts.length - 1;
      const hidden = parts.slice(0, folderParts).findIndex((p) => p.startsWith("."));
      if (hidden >= 0) {
        hiddenFolders.add(parts.slice(0, hidden + 1).join("/"));
        continue;
      }
    }
    if (entry.kind === "skip") {
      report.skipped.push(parts.join("/"));
      continue;
    }
    const name = entry.kind === "folder" ? undefined : parts.pop()!;
    let at = root;
    for (const part of parts) {
      let next = at.folders.get(part);
      if (!next) at.folders.set(part, (next = folder()));
      at = next;
    }
    if (name === undefined || entry.kind === "folder") continue;
    const path = [...parts, name].join("/");
    const as = kind(path);
    if (as === "skip") {
      report.skipped.push(path);
      continue;
    }
    at.files.set(name, { path, size: entry.size, binary: as === "binary", read: entry.read });
    if (as === "xml") xmlBytes += entry.size;
    total++;
  }
  report.skipped.push(...hiddenFolders);
  report.failed.push(...missing);
  report.bulk = bulk === "always" || (bulk === "auto" && xmlBytes >= BULK_IMPORT_BYTES);

  const progress = (path: string) =>
    onProgress?.({ total, stored: report.stored, failed: report.failed.length, path });

  /** Creates a collection unless it exists, and in bulk mode defers its
   * value index; false (with the error in the report) if the server
   * refused. */
  const ensure = async (path: string, shown: string): Promise<boolean> => {
    try {
      try {
        await client.createCollection(database, path);
        report.collections++;
      } catch (e) {
        if (code(e) !== "urdr:RES0002") throw e;
      }
      if (report.bulk) await client.deferValueIndex(database, path);
      return true;
    } catch (e) {
      if (endsImport(e)) throw e;
      report.failed.push({ path: shown, error: asError(e) });
      return false;
    }
  };

  // An empty collection is the database's top level, which holds
  // collections only: top-level folders become top-level collections, and
  // files directly in the folder fail.
  if (collection === "") await client.listCollection(database, "");
  else if (!(await ensure(collection, ""))) throw report.failed.pop()!.error;
  // Index settings to declare once the documents are stored, checked
  // before anything is stored.
  const declare =
    manifest && !options.skipIndexes ? await indexesToDeclare(client, manifest, database, collection) : [];
  const inCollection = (into: string, name: string) => (into ? `${into}/${name}` : name);

  // Files of a folder are stored before its sub-folders are entered, in
  // name order, as the Rust client does.
  const byName = <T>(m: Map<string, T>) => [...m].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
  const pending: [Folder, string, string][] = [[root, collection, ""]];
  while (pending.length > 0) {
    const [dir, into, inside] = pending.pop()!;
    // Stores in flight never reject: an error that ends the import is kept
    // in `fatal` and thrown once they are all answered.
    const flight = new Set<Promise<void>>();
    let fatal: unknown;
    const settle = async () => {
      await Promise.all(flight);
      if (fatal !== undefined) throw fatal;
    };
    for (const [name, file] of byName(dir.files)) {
      if (signal?.aborted) {
        await Promise.all(flight);
        signal.throwIfAborted();
      }
      let data: Uint8Array;
      try {
        data = await file.read();
      } catch (e) {
        report.failed.push({ path: file.path, error: asError(e) });
        progress(file.path);
        continue;
      }
      if (!file.binary && isExistContents(file.path, data)) {
        report.skipped.push(file.path);
        progress(file.path);
        continue;
      }
      if (into === "") {
        report.failed.push({
          path: file.path,
          error: new Error("a document must be stored in a collection; name one to import into"),
        });
        progress(file.path);
        continue;
      }
      const send = file.binary ? client.storeBinary.bind(client) : client.storeDocument.bind(client);
      const store: Promise<void> = send(database, `${into}/${name}`, data, { mode: "upsert" })
        .then(
          () => {
            report.stored++;
            report.bytes += data.byteLength;
          },
          (e: unknown) => {
            if (endsImport(e)) fatal ??= e;
            else report.failed.push({ path: file.path, error: asError(e) });
          },
        )
        .then(() => {
          flight.delete(store);
          progress(file.path);
        });
      flight.add(store);
      while (flight.size >= IN_FLIGHT) await Promise.race(flight);
      if (fatal !== undefined) await settle();
    }
    await settle();
    // Created in name order, and pushed in reverse so they are visited in
    // name order too.
    const next: [Folder, string, string][] = [];
    for (const [name, sub] of byName(dir.folders)) {
      const shown = inside ? `${inside}/${name}` : name;
      const child = inCollection(into, name);
      if (await ensure(child, shown)) next.push([sub, child, shown]);
    }
    pending.push(...next.reverse());
  }

  // The build covers the whole database, but names a collection the
  // import filled: at the top level, the first top-level one.
  const buildIn = !report.bulk
    ? undefined
    : collection !== ""
      ? collection
      : (await client.listCollection(database, "")).collections[0];
  if (buildIn !== undefined) {
    try {
      await client.buildValueIndexes(database, buildIn);
    } catch (e) {
      // Building needs `manage` on the database; an import that chose bulk
      // mode itself leaves the build to the server.
      if (bulk !== "auto" || code(e) !== "urdr:PERM0001") throw e;
      report.buildLeftToServer = true;
    }
  }
  await declareIndexes(client, database, declare, report);
  const compact = compaction === "always" || (compaction === "auto" && report.bytes >= COMPACT_AFTER_IMPORT_BYTES);
  if (compact) {
    try {
      report.compacted = await client.compactDatabase(database);
    } catch (e) {
      // Compacting needs `manage` on the database; an import that was not
      // asked to compact leaves that to a manager.
      if (compaction !== "auto" || code(e) !== "urdr:PERM0001") throw e;
    }
  }
  return report;
}

/**
 * The index settings of `manifest` to declare in `collection` of
 * `database`, each with its target collection, less the indexes the target
 * has already, declared the same, as the Rust client finds them. Rejects
 * if the target has an index of a name the manifest lists, declared
 * otherwise.
 */
async function indexesToDeclare(
  client: ImportTarget,
  manifest: Manifest,
  database: string,
  collection: string,
): Promise<[string, ManifestIndexes][]> {
  if (manifest.indexes.length === 0) return [];
  const existing = await client.listIndexes(database, "");
  const out: [string, ManifestIndexes][] = [];
  for (const i of manifest.indexes) {
    const target = i.collection === "" ? collection : collection ? `${collection}/${i.collection}` : i.collection;
    const wanted: ManifestIndexes = { ...i, full_text: [...i.full_text], range: [...i.range] };
    const has = existing.find((c) => c.collection === target);
    if (has) {
      const now = manifestIndexes(has, i.collection);
      const differs = (what: string, name: string) =>
        new Error(
          `${database}/${target} has a ${what} index ${JSON.stringify(name)} already, declared otherwise than in the export, so nothing was imported. Drop that index, import somewhere else, or leave the export's index settings out (skipIndexes)`,
        );
      for (const kind of ["full_text", "range"] as const) {
        for (const f of now[kind]) {
          const list = wanted[kind] as { name: string }[];
          const at = list.findIndex((w) => w.name === f.name);
          if (at < 0) continue;
          if (JSON.stringify(list[at]) !== JSON.stringify(f)) {
            throw differs(kind === "range" ? "range" : "full-text", f.name);
          }
          list.splice(at, 1);
        }
      }
    }
    out.push([target, wanted]);
  }
  return out;
}

/**
 * Declares the index settings {@link indexesToDeclare} gave: the value
 * index turned off where the export had it off, and the full-text and
 * range indexes, each built for the stored documents. One the server
 * refuses is listed in {@link ImportReport.failed}.
 */
async function declareIndexes(
  client: ImportTarget,
  database: string,
  declare: [string, ManifestIndexes][],
  report: ImportReport,
): Promise<void> {
  for (const [target, i] of declare) {
    if (target === "") {
      report.failed.push({
        path: `${database} (indexes)`,
        error: new Error("the top level of a database has no indexes; import into a collection"),
      });
      continue;
    }
    const steps: [string, () => Promise<void>, boolean][] = [];
    if (!i.value_index) steps.push(["value index off", () => client.setValueIndex(database, target, false), false]);
    for (const f of i.full_text) {
      steps.push([
        `full-text index ${f.name}`,
        () => client.createFullTextIndex(database, target, f.name, fullTextFromManifest(f)),
        true,
      ]);
    }
    for (const r of i.range) {
      steps.push([`range index ${r.name}`, () => client.createRangeIndex(database, target, r.name, rangeFromManifest(r)), true]);
    }
    for (const [what, step, counted] of steps) {
      try {
        await step();
        if (counted) report.indexes++;
      } catch (e) {
        if (endsImport(e)) throw e;
        report.failed.push({ path: `${database}/${target} (${what})`, error: asError(e) });
      }
    }
  }
}

/**
 * The entries an import stores for an export's `manifest`, from the entries
 * of its folder: each collection and resource under its stored path,
 * reading the file the manifest names, and the kind of each resource by
 * that path. Files the manifest does not list are left out; a listed file
 * that is not there is reported. Names are compared in Unicode normal form
 * C, as macOS may give them in another.
 */
function fromManifest(
  manifest: Manifest,
  listed: ImportEntry[],
): { entries: ImportEntry[]; kinds: Map<string, "xml" | "binary">; missing: { path: string; error: Error }[] } {
  const files = new Map<string, Extract<ImportEntry, { read(): Promise<Uint8Array> }>>();
  for (const e of listed) {
    if (e.kind !== "folder" && e.kind !== "skip") files.set(e.path.normalize("NFC"), e);
  }
  const entries: ImportEntry[] = manifest.collections.map((c) => ({ kind: "folder" as const, path: c.path }));
  const kinds = new Map<string, "xml" | "binary">();
  const missing: { path: string; error: Error }[] = [];
  for (const r of manifest.resources) {
    const file = files.get(r.file.normalize("NFC"));
    if (!file) {
      missing.push({ path: r.file, error: new Error(`${MANIFEST_NAME} lists it, but the folder does not have it`) });
      continue;
    }
    entries.push({ path: r.path, size: file.size, read: () => file.read() });
    kinds.set(r.path, r.kind ?? "xml");
  }
  return { entries, kinds, missing };
}
