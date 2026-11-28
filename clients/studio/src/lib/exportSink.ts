// Where Studio writes an export of a database or a collection (decision
// `studio-export`): into a folder the user picks, where the browser can
// open folders (Chrome, Edge, the desktop app), or else into a zip file it
// downloads. Either holds exactly what `urdr export` writes, so `urdr
// import`, or Upload folder, reads it back.
import type { ExportSink } from "@urdr/client";
import { writeZip, type ZipEntry } from "./zip";

type Directory = FileSystemDirectoryHandle & { values(): AsyncIterable<FileSystemHandle> };

/** Thrown when the folder picked is not empty, as `urdr export` refuses. */
export class FolderNotEmptyError extends Error {
  constructor(name: string) {
    super(`The folder ${name} is not empty. Export into a new or empty folder.`);
  }
}

/** The entry called `name` in `dir`, if there is one. */
async function entry(dir: Directory, name: string): Promise<FileSystemHandle | undefined> {
  for await (const h of dir.values()) if (h.name === name) return h;
  return undefined;
}

async function folderOf(root: Directory, parts: string[]): Promise<Directory> {
  let dir = root;
  for (const part of parts) dir = (await dir.getDirectoryHandle(part)) as Directory;
  return dir;
}

/**
 * A sink writing into `handle`, which must be empty. A name already there
 * counts as taken whatever its case, since the folder's disk may take
 * `A.xml` and `a.xml` as one file.
 */
export async function folderSink(handle: FileSystemDirectoryHandle): Promise<ExportSink> {
  const root = handle as Directory;
  for await (const _ of root.values()) throw new FolderNotEmptyError(handle.name);
  const split = (path: string) => {
    const parts = path.split("/");
    return { parent: parts.slice(0, -1), name: parts[parts.length - 1]! };
  };
  const taken = async (path: string) => {
    const { parent, name } = split(path);
    const dir = await folderOf(root, parent);
    const lower = name.toLowerCase();
    for await (const h of dir.values()) if (h.name === name || h.name.toLowerCase() === lower) return true;
    return false;
  };
  return {
    name: handle.name,
    exists: taken,
    async folder(path) {
      if (await taken(path)) return false;
      const { parent, name } = split(path);
      await (await folderOf(root, parent)).getDirectoryHandle(name, { create: true });
      return true;
    },
    async file(path, data) {
      if (await taken(path)) return false;
      const { parent, name } = split(path);
      const file = await (await folderOf(root, parent)).getFileHandle(name, { create: true });
      const out = await file.createWritable();
      await out.write(new Blob([data as BlobPart]));
      await out.close();
      return true;
    },
    async manifest(text) {
      // Studio never overwrites: the folder was empty, and no file of the
      // export bears the manifest's name.
      if (await entry(root, "urdr-export.json")) throw new Error("urdr-export.json exists already in the folder.");
      const file = await root.getFileHandle("urdr-export.json", { create: true });
      const out = await file.createWritable();
      await out.write(new Blob([text]));
      await out.close();
    },
  };
}

/** The most a zip may hold: Studio writes no ZIP64, whose sizes go past
 * 4 GiB; a little is kept for the archive's own records. */
export const MOST_ZIPPED = 0xffff_ffff - (64 << 20);

/**
 * A sink collecting the export as a zip archive, every file under one
 * folder called `name`, so that unpacking it gives the export's folder.
 * `archive` gives the archive once the manifest is written.
 */
export function zipSink(name: string, most = MOST_ZIPPED): { sink: ExportSink; archive: () => Blob | undefined } {
  const entries: ZipEntry[] = [];
  const names = new Set<string>();
  const now = Date.now();
  let total = 0;
  let archive: Blob | undefined;
  // Unpacked on any disk: names that differ only in case are one there.
  const add = (path: string, data: Uint8Array) => {
    const key = path.toLowerCase();
    if (names.has(key)) return false;
    total += data.byteLength;
    if (total > most) {
      throw new Error(
        "The export is larger than a zip file Studio can write (4 GB). Export it in Chrome or Edge, which write into a folder, or with urdr export.",
      );
    }
    names.add(key);
    entries.push({ path: `${name}/${path}`, data, modified: now });
    return true;
  };
  return {
    sink: {
      name: `${name}.zip`,
      exists: (path) => Promise.resolve(names.has(path.toLowerCase())),
      folder: (path) => Promise.resolve(add(`${path}/`, new Uint8Array())),
      file: (path, data) => Promise.resolve(add(path, data)),
      async manifest(text) {
        add("urdr-export.json", new TextEncoder().encode(text));
        entries.unshift({ path: `${name}/`, data: new Uint8Array(), modified: now });
        archive = await writeZip(entries);
      },
    },
    archive: () => archive,
  };
}

/** The name an export of `path` in `database` is saved under: the
 * database's, and the collection's last part after it. */
export function exportName(database: string, path: string): string {
  const last = path.split("/").filter(Boolean).pop();
  const raw = last ? `${database}-${last}` : database;
  return raw.replace(/[\\/:*?"<>|\u0000-\u001f]/g, "_") || "export";
}
