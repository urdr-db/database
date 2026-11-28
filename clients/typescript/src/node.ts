/** Connecting from Node.js over TLS. */
import { existsSync } from "node:fs";
import { lstat, mkdir, open, readdir, readFile, rename, writeFile } from "node:fs/promises";
import { basename, join } from "node:path";
import * as tls from "node:tls";
import { Client, type Credentials, type Transport, withinConnectTimeout } from "./client.js";
import { MANIFEST_NAME, checkExport, exportTo, type ExportReport, type ExportSink } from "./export.js";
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
 * manifest then. {@link exportTo} writes the same files anywhere else.
 */
export async function exportPath(
  client: Client,
  database: string,
  collection: string,
  folder: string,
): Promise<ExportReport> {
  checkExport(client);
  try {
    if ((await readdir(folder)).length > 0) {
      throw new Error(`${folder}: the folder is not empty; export into a new or empty folder`);
    }
  } catch (e) {
    if (errno(e) !== "ENOENT") throw e;
    await mkdir(folder, { recursive: true });
  }
  const at = (path: string) => join(folder, ...path.split("/"));
  const created = async (write: () => Promise<unknown>) => {
    try {
      await write();
      return true;
    } catch (e) {
      if (errno(e) === "EEXIST") return false;
      throw e;
    }
  };
  const sink: ExportSink = {
    name: folder,
    exists: (path) => Promise.resolve(existsSync(at(path))),
    folder: (path) => created(() => mkdir(at(path))),
    file: (path, data) => created(() => writeFile(at(path), data, { flag: "wx" })),
    async manifest(text) {
      // Written under another name first, so a manifest is whole when it is there.
      const part = join(folder, `${MANIFEST_NAME}.part`);
      const handle = await open(part, "w");
      try {
        await handle.writeFile(text);
        await handle.sync();
      } finally {
        await handle.close();
      }
      await rename(part, join(folder, MANIFEST_NAME));
    },
  };
  return exportTo(client, database, collection, sink);
}
