/** Connecting from Node.js over TLS. */
import { existsSync } from "node:fs";
import { lstat, mkdir, open, readdir, readFile, rename, writeFile } from "node:fs/promises";
import { basename, join } from "node:path";
import * as tls from "node:tls";
import { Client, type Credentials, type Transport, withinConnectTimeout } from "./client.js";
import {
  MANIFEST_FORMAT,
  MANIFEST_NAME,
  MANIFEST_VERSION,
  MAX_FILE_NAME,
  exportFileName,
  exportedIndexes,
  shortenedFileName,
  type ExportReport,
  type ManifestEntry,
} from "./export.js";
import { LIST_IN_TRANSACTION_MINOR, TRANSACTIONS_MINOR } from "./frame.js";
import { importKind, type ImportEntry, type ImportOptions, type ImportReport } from "./import.js";

/** ALPN protocol id of Ratatoskr 1. */
export const ALPN = "ratatoskr/1";
/** Default server port. */
export const DEFAULT_PORT = 7878;

export interface ConnectOptions extends Credentials {
  host?: string;
  port?: number;
  /**
   * Trusted certificate authorities in PEM form, for a server with a
   * self-signed certificate (its `server.crt`). System CAs otherwise.
   */
  ca?: string | Buffer | Array<string | Buffer>;
  /** Host name to check the certificate against; `host` by default. */
  servername?: string;
  /** Largest frame payload this client accepts; 16 MiB by default. */
  maxFrameSize?: number;
}

class TlsTransport implements Transport {
  readonly channelBinding: Uint8Array | undefined;

  constructor(private readonly socket: tls.TLSSocket) {
    // RFC 9266: 32 bytes from the TLS exporter, empty context.
    this.channelBinding = new Uint8Array(socket.exportKeyingMaterial(32, "EXPORTER-Channel-Binding", Buffer.alloc(0)));
  }

  start(onData: (bytes: Uint8Array) => void, onClose: (error?: Error) => void): void {
    this.socket.on("data", (b: Buffer) => onData(new Uint8Array(b.buffer, b.byteOffset, b.byteLength)));
    this.socket.on("error", (e) => onClose(e));
    this.socket.on("close", () => onClose());
  }

  write(bytes: Uint8Array): void {
    this.socket.write(bytes);
  }

  close(): void {
    this.socket.end();
  }
}

/** Connects over TLS 1.3 and logs in with SCRAM-SHA-256-PLUS. */
export async function connect(options: ConnectOptions): Promise<Client> {
  const host = options.host ?? "localhost";
  const port = options.port ?? DEFAULT_PORT;
  let socket: tls.TLSSocket | undefined;
  const work = (async () => {
    socket = await new Promise<tls.TLSSocket>((resolve, reject) => {
      const s = tls.connect({
        host,
        port,
        servername: options.servername ?? host,
        ca: options.ca,
        minVersion: "TLSv1.3",
        ALPNProtocols: [ALPN],
      });
      socket = s;
      // Requests are written in pieces and then answered: without this, the
      // last piece of each can wait for the server's delayed acknowledgement
      // (Nagle's algorithm).
      s.setNoDelay(true);
      s.once("secureConnect", () => resolve(s));
      s.once("error", reject);
    });
    if (socket.alpnProtocol && socket.alpnProtocol !== ALPN) {
      socket.destroy();
      throw new Error(`server chose ALPN protocol ${socket.alpnProtocol}, not ${ALPN}`);
    }
    return Client.open(new TlsTransport(socket), options, options.maxFrameSize);
  })();
  return withinConnectTimeout(options.connectTimeoutMs, `${host}:${port}`, work, () => socket?.destroy());
}

/**
 * The entries of a folder on disk, for {@link Client.importFiles}: its
 * files and sub-folders, recursively, with paths inside it. Symbolic links
 * are never followed; they are listed as entries of kind `"skip"`. A file
 * gives one entry named after it.
 */
export async function readFolder(source: string): Promise<ImportEntry[]> {
  const fileEntry = (path: string, full: string, size: number): ImportEntry => ({
    path,
    size,
    read: async () => new Uint8Array(await readFile(full)),
  });
  const meta = await lstat(source);
  if (meta.isFile()) return [fileEntry(basename(source), source, meta.size)];
  if (!meta.isDirectory()) return [{ kind: "skip", path: basename(source) }];
  const entries: ImportEntry[] = [];
  const pending = [""];
  while (pending.length > 0) {
    const inside = pending.pop()!;
    for (const d of await readdir(join(source, inside), { withFileTypes: true })) {
      const path = inside ? `${inside}/${d.name}` : d.name;
      const full = join(source, inside, d.name);
      if (d.isDirectory()) {
        entries.push({ kind: "folder", path });
        pending.push(path);
      } else if (d.isFile()) {
        entries.push(fileEntry(path, full, importKind(d.name) === "skip" ? 0 : (await lstat(full)).size));
      } else {
        entries.push({ kind: "skip", path });
      }
    }
  }
  return entries;
}

/**
 * Imports a file or a folder tree from disk into `collection` of
 * `database`, as `urdr import` does: a file is stored as
 * `collection/NAME`, a folder's files the same way, and each
 * sub-folder becomes a sub-collection; see {@link Client.importFiles}.
 * Rejects if `source` cannot be read at all.
 */
export async function importPath(
  client: Client,
  source: string,
  database: string,
  collection: string,
  options: ImportOptions = {},
): Promise<ImportReport> {
  return client.importFiles(database, collection, await readFolder(source), options);
}

const errno = (e: unknown) => (e as NodeJS.ErrnoException | undefined)?.code;

/** The error for a file or folder the file system has already: two stored
 * names it takes as one, as the Rust client says it. */
function clash(stored: string, file: string): Error {
  return new Error(
    `${stored}: ${file} exists already, written for another name. This file system takes names that differ only in case, or in how accents are written, as one name, so the export stopped. Export to a disk that tells them apart (most Linux file systems do), or rename one of the two`,
  );
}

const joinPath = (a: string, b: string) => (a ? `${a}/${b}` : b);

/**
 * Exports `collection` of `database`, or the whole database for an empty
 * `collection`, into `folder` on disk, as `urdr export` does (decision
 * `xml-export`): each collection a folder, each XML document a file with
 * its bytes exactly as stored, each binary resource a file with its bytes,
 * names files cannot hold written another way ({@link exportFileName}),
 * and last {@link MANIFEST_NAME}, which {@link importPath} reads to give
 * back the same names and kinds. `folder` is created if missing and must be
 * empty. Everything is read in one transaction, so the export shows the
 * database at one moment (protocol 1.18; {@link ExportReport.oneMoment}
 * says whether it could). Rejects at the first error, and writes no
 * manifest then.
 */
export async function exportPath(
  client: Client,
  database: string,
  collection: string,
  folder: string,
): Promise<ExportReport> {
  collection = collection.replace(/^\/+|\/+$/g, "");
  const version = client.welcome?.version;
  const minor = version?.major === 1 ? version.minor : 0;
  if (minor < TRANSACTIONS_MINOR) throw new Error(`this server cannot export: it needs protocol 1.${TRANSACTIONS_MINOR}`);
  try {
    if ((await readdir(folder)).length > 0) {
      throw new Error(`${folder}: the folder is not empty; export into a new or empty folder`);
    }
  } catch (e) {
    if (errno(e) !== "ENOENT") throw e;
    await mkdir(folder, { recursive: true });
  }
  const oneMoment = minor >= LIST_IN_TRANSACTION_MINOR;
  const taken = new Date().toISOString().replace(/\.\d+Z$/, "Z");
  // The index declarations, read just before the transaction begins:
  // listing them is not a step of one.
  const indexes = exportedIndexes(await client.listIndexes(database, ""), collection);
  const report: ExportReport = {
    folder,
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
      const here = file ? join(folder, ...file.split("/")) : folder;
      const top = relative === "";
      let cut = 0;
      const nameFor = (name: string) => {
        const full = exportFileName(name, top);
        if (new TextEncoder().encode(full).length <= MAX_FILE_NAME) return full;
        for (;;) {
          const candidate = shortenedFileName(full, `%~${++cut}`);
          if (!existsSync(join(here, candidate))) return candidate;
        }
      };
      for (const r of listing.resources) {
        const path = joinPath(relative, r.name);
        const name = nameFor(r.name);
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
        try {
          await writeFile(join(here, name), got.data, { flag: "wx" });
        } catch (e) {
          throw errno(e) === "EEXIST" ? clash(path, join(here, name)) : e;
        }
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
        const dirName = nameFor(name);
        try {
          await mkdir(join(here, dirName));
        } catch (e) {
          throw errno(e) === "EEXIST" ? clash(path, join(here, dirName)) : e;
        }
        report.collections++;
        const dirFile = joinPath(file, dirName);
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
  // Written under another name first, so a manifest is whole when it is there.
  const part = join(folder, `${MANIFEST_NAME}.part`);
  const handle = await open(part, "w");
  try {
    await handle.writeFile(JSON.stringify(manifest, null, 2) + "\n");
    await handle.sync();
  } finally {
    await handle.close();
  }
  await rename(part, join(folder, MANIFEST_NAME));
  return report;
}
