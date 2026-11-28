// Copying a backup between the server and the user's machine in Studio
// (decision `backup-transfer`): a download goes into a folder the user picks
// where the browser can open folders, or else into a zip file, as an export
// does (decision `studio-export`); an upload reads a folder the user picks.
// Either holds what `urdr backup` writes, so `urdr upload-backup` takes it.
import type { BackupFile, BackupFileWriter, BackupSink, BackupSource } from "@urdr/client";
import { FolderNotEmptyError, MOST_ZIPPED } from "./exportSink";
import { writeZip, type ZipEntry } from "./zip";

type Directory = FileSystemDirectoryHandle & { values(): AsyncIterable<FileSystemHandle> };

/** What a file's writer must take: the browser's and the desktop app's both do. */
interface Appending {
  write(data: Blob): Promise<void>;
  close(): Promise<void>;
  abort?(): Promise<void>;
}

/**
 * A writer taking a file's pieces in any order and appending them in order,
 * so that it needs no writing at an offset, which the desktop app's files
 * lack, and holds only the pieces that came early.
 */
function inOrder(out: Appending, path: string, size: number): BackupFileWriter {
  const early = new Map<number, Uint8Array>();
  let next = 0;
  let queue = Promise.resolve();
  let closed = false;
  return {
    write(offset, data) {
      early.set(offset, data);
      queue = queue.then(async () => {
        for (let piece = early.get(next); piece; piece = early.get(next)) {
          early.delete(next);
          await out.write(new Blob([piece as BlobPart]));
          next += piece.byteLength;
        }
      });
      return queue;
    },
    async finish() {
      await queue;
      if (next !== size) throw new Error(`${path}: ${next} of ${size} bytes came`);
      closed = true;
      await out.close();
    },
    async close() {
      // A failed download: the browser drops what was written of the file.
      if (!closed) await out.abort?.().catch(() => undefined);
    },
  };
}

/** A sink writing a backup into `handle`, which must be empty, as `urdr backup` asks. */
export async function backupFolderSink(handle: FileSystemDirectoryHandle): Promise<BackupSink> {
  const root = handle as Directory;
  for await (const _ of root.values()) throw new FolderNotEmptyError(handle.name);
  return {
    async file(parts, size) {
      let dir: FileSystemDirectoryHandle = root;
      for (const part of parts.slice(0, -1)) dir = await dir.getDirectoryHandle(part, { create: true });
      const file = await dir.getFileHandle(parts[parts.length - 1]!, { create: true });
      return inOrder((await file.createWritable()) as unknown as Appending, parts.join("/"), size);
    },
  };
}

/**
 * A sink collecting a backup as a zip archive, under one folder called
 * `name`, so that unpacking it gives the folder Upload takes. `archive`
 * gives the archive once every file is written.
 */
export function backupZipSink(name: string, most = MOST_ZIPPED): { sink: BackupSink; archive: () => Promise<Blob> } {
  const entries: ZipEntry[] = [];
  const now = Date.now();
  let total = 0;
  return {
    sink: {
      async file(parts, size) {
        total += size;
        if (total > most) {
          throw new Error(
            "The backup is larger than a zip file Studio can write (4 GB). Download it in Chrome or Edge, which write into a folder, or with urdr backup.",
          );
        }
        const data = new Uint8Array(size);
        let written = 0;
        return {
          write: async (offset, piece) => {
            data.set(piece, offset);
            written += piece.byteLength;
          },
          finish: async () => {
            if (written !== size) throw new Error(`${parts.join("/")}: ${written} of ${size} bytes came`);
            entries.push({ path: `${name}/${parts.join("/")}`, data, modified: now });
          },
          close: async () => undefined,
        };
      },
    },
    archive: () => writeZip([{ path: `${name}/`, data: new Uint8Array(), modified: now }, ...entries]),
  };
}

/** Files a system leaves in folders on its own; an upload skips them. */
const SYSTEM_FILE = /^(\.DS_Store|Thumbs\.db|desktop\.ini|\._.*)$/i;

/** The folder a picked folder's files are in, from the first file's path. */
export function pickedFolderName(files: readonly File[]): string {
  return files[0]?.webkitRelativePath.split("/")[0] ?? "";
}

/**
 * The backup in a folder the user picked, its files as the folder input
 * gives them: their paths start with the folder's own name, which is not
 * part of the backup. Files the system adds, such as `.DS_Store`, are left
 * out; anything else that is no part of a backup makes the upload refuse.
 */
export function backupSourceOf(files: readonly File[]): BackupSource {
  const byPath = new Map<string, File>();
  for (const f of files) {
    const parts = f.webkitRelativePath.split("/").slice(1);
    if (parts.length === 0 || SYSTEM_FILE.test(parts[parts.length - 1]!) || parts.includes("__MACOSX")) continue;
    byPath.set(parts.join("/"), f);
  }
  if (!byPath.has("backup.json")) {
    throw new Error("That folder holds no backup: it has no backup.json. Pick the folder a backup was downloaded into.");
  }
  const list: BackupFile[] = [...byPath].map(([path, f]) => ({ path, size: f.size }));
  list.sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  return {
    files: list,
    read: async (path, offset, length) => new Uint8Array(await byPath.get(path)!.slice(offset, offset + length).arrayBuffer()),
  };
}

/** The name a backup of `database` with id `id` is downloaded under. */
export function backupFolderName(database: string, id: string): string {
  return `${database}-${id}`.replace(/[\\/:*?"<>|\u0000-\u001f]/g, "_");
}

/** The database a downloaded backup's folder seems to be of: its name
 * without the backup's id, as {@link backupFolderName} gives it. */
export function databaseOfFolder(folder: string): string {
  return folder.replace(/-\d{8}T\d{6}Z(-\d+)?$/, "");
}
