/**
 * What copying a backup needs on either side (decision `backup-transfer`):
 * which paths a backup may hold, and how its files are cut into pieces.
 */
import type { BackupFile, BackupInfo, Client } from "./client.js";

/** The largest piece asked for or sent in one request: 1 MiB. */
export const BACKUP_PIECE = 1 << 20;

/** How many pieces are in flight at once. */
export const BACKUP_PIECES_IN_FLIGHT = 8;

/**
 * The parts of `path`, a file of a backup, or `undefined` when it is none:
 * `backup.json`, or a path under `database/` of plain parts, so that it stays
 * inside a folder on every system, whatever a server sends.
 */
export function backupFileParts(path: string): string[] | undefined {
  const parts = path.split("/");
  const top = parts.length === 1 ? parts[0] === "backup.json" : parts[0] === "database";
  const plain = (p: string) =>
    p !== "" && p !== "." && p !== ".." && !/[\\:*?"<>|\u0000-\u001f\u007f]/.test(p);
  return top && parts.every(plain) ? parts : undefined;
}

/**
 * The pieces of a file of `size` bytes, as offsets and lengths of at most
 * `piece` bytes; one empty piece for an empty file, so that it is written too.
 */
export function backupPieces(size: number, piece = BACKUP_PIECE): [number, number][] {
  const out: [number, number][] = [];
  for (let offset = 0; offset < size; offset += piece) out.push([offset, Math.min(piece, size - offset)]);
  return out.length > 0 ? out : [[0, 0]];
}

/**
 * Runs `step` for each item, {@link BACKUP_PIECES_IN_FLIGHT} at a time; after
 * a failure it starts no more, waits for those running and rejects with the
 * first error. `items` may grow while it runs.
 */
async function inFlight<T>(items: T[], step: (item: T) => Promise<void>): Promise<void> {
  let failed: unknown;
  let next = 0;
  const worker = async () => {
    while (failed === undefined && next < items.length) {
      const item = items[next++]!;
      try {
        await step(item);
      } catch (e) {
        failed ??= e;
      }
    }
  };
  await Promise.all(Array.from({ length: BACKUP_PIECES_IN_FLIGHT }, worker));
  if (failed !== undefined) throw failed;
}

/** One file {@link downloadBackupTo} writes, its pieces in any order. */
export interface BackupFileWriter {
  /** Writes `data` at `offset`. */
  write(offset: number, data: Uint8Array): Promise<void>;
  /** Every piece is written: make the file whole and lasting. */
  finish(): Promise<void>;
  /** Called last, after `finish` or after a failure. */
  close(): Promise<void>;
}

/** Where {@link downloadBackupTo} writes a backup's files. */
export interface BackupSink {
  /** Makes file `path`, given as {@link backupFileParts} returns it, of `size` bytes. */
  file(parts: string[], size: number): Promise<BackupFileWriter>;
}

/** What {@link downloadBackupTo} wrote. */
export interface BackupCopied {
  /** The files written. */
  files: number;
  /** Their size, in bytes. */
  bytes: number;
}

/**
 * Writes backup `id` of `database` through `sink`: `backup.json` and the
 * files under `database/`, exactly as the server keeps them (protocol 1.19,
 * decision `backup-transfer`). `downloadBackup` in the Node.js entry point
 * writes them into a folder; Studio, into a folder or a zip. Administrators
 * only. Rejects at the first error.
 */
export async function downloadBackupTo(
  client: Client,
  database: string,
  id: string,
  sink: BackupSink,
): Promise<BackupCopied> {
  const files = await client.backupFiles(database, id);
  const writers: BackupFileWriter[] = [];
  try {
    for (const f of files) {
      const parts = backupFileParts(f.path);
      if (!parts) throw new Error(`${JSON.stringify(f.path)} is not a file of a backup`);
      writers.push(await sink.file(parts, f.size));
    }
    const pieces: [number, number, number][] = [];
    files.forEach((f, i) => {
      if (f.size > 0) for (const [offset, length] of backupPieces(f.size)) pieces.push([i, offset, length]);
    });
    await inFlight(pieces, async ([i, offset, length]) => {
      const data = await client.readBackupFile(database, id, files[i]!.path, offset, length);
      if (data.byteLength === 0 || data.byteLength > length) {
        throw new Error(`${files[i]!.path}: the server sent ${data.byteLength} bytes at ${offset}, of ${length} asked for`);
      }
      await writers[i]!.write(offset, data);
      // A frame holds less than asked: ask for the rest.
      if (data.byteLength < length) pieces.push([i, offset + data.byteLength, length - data.byteLength]);
    });
    for (const w of writers) await w.finish();
  } finally {
    for (const w of writers) await w.close();
  }
  return { files: files.length, bytes: files.reduce((n, f) => n + f.size, 0) };
}

/** A backup to upload: its files, as {@link downloadBackupTo} wrote them. */
export interface BackupSource {
  /** Every file, by path inside the backup with `/` between parts. */
  files: BackupFile[];
  /** Exactly `length` bytes of file `path` from `offset`. */
  read(path: string, offset: number, length: number): Promise<Uint8Array>;
}

/**
 * Uploads `source` as a backup of `database` on the server, which need not
 * exist (decision `backup-transfer`). The server keeps the time it was taken
 * and gives it an id from it; `restoreDatabase` makes a database from it.
 * `uploadBackup` in the Node.js entry point reads a folder; Studio, a folder
 * the user picks. Administrators only. Rejects at the first error; the
 * server keeps nothing of it then.
 */
export async function uploadBackupFrom(client: Client, source: BackupSource, database: string): Promise<BackupInfo> {
  const files = source.files;
  for (const f of files) {
    if (!backupFileParts(f.path)) {
      throw new Error(`${f.path} is no part of a backup, which holds backup.json and the database folder only`);
    }
  }
  const upload = await client.startBackupUpload(database);
  try {
    // Each piece fits in a frame the server takes.
    const most = client.welcome?.maxFrameSize || BACKUP_PIECE + 4096;
    const piece = Math.min(BACKUP_PIECE, Math.max(4096, most - 4096));
    const pieces: [number, number, number][] = [];
    files.forEach((f, i) => {
      for (const [offset, length] of backupPieces(f.size, piece)) pieces.push([i, offset, length]);
    });
    await inFlight(pieces, async ([i, offset, length]) => {
      const data = await source.read(files[i]!.path, offset, length);
      if (data.byteLength !== length) throw new Error(`${files[i]!.path} changed while it was uploaded`);
      await client.writeBackupUpload(database, upload, files[i]!.path, offset, data);
    });
    return await client.finishBackupUpload(database, upload, files);
  } catch (e) {
    await client.cancelBackupUpload(database, upload).catch(() => undefined);
    throw e;
  }
}
