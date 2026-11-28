// A project kept in a folder on the user's disk (work package ST-13 part 3,
// decision `studio-projects`, ST-D15), through the File System Access API
// of Chromium browsers. The folder holds the project's files as ordinary
// files, so they can be backed up, opened in other editors or kept in git;
// `.urdr-project.json` in it holds the project's icon, colour, bookmarks
// and links, as in a zip. Studio keeps only the folder's handle.
//
// Files of other kinds in the folder (a README, images, a `.git` folder)
// are not shown and never changed: Studio refuses to move or delete a
// folder that holds any, rather than lose them. A file changed on disk
// since Studio read it is not overwritten without asking.
import { MANIFEST, type Bookmark, type FileLink, type PublishTarget } from "./projects";
import { DESKTOP } from "./app";
import { pickNativeFolder } from "./desktop";

/** The parts of the File System Access API Studio uses that TypeScript's
 * DOM types leave out. */
interface PermissionHandle {
  queryPermission?(options: { mode: "read" | "readwrite" }): Promise<PermissionState>;
  requestPermission?(options: { mode: "read" | "readwrite" }): Promise<PermissionState>;
}
type Directory = FileSystemDirectoryHandle & PermissionHandle & { values(): AsyncIterable<FileSystemHandle> };

declare global {
  interface Window {
    showDirectoryPicker?(options?: { id?: string; mode?: "read" | "readwrite" }): Promise<FileSystemDirectoryHandle>;
  }
}

/** Whether this browser can keep a project in a folder on disk. */
export function foldersSupported(): boolean {
  // The desktop app opens folders on every system (ST-15).
  if (DESKTOP) return true;
  return typeof window !== "undefined" && typeof window.showDirectoryPicker === "function";
}

/** The extensions of the files a folder project shows. */
const SHOWN = /\.(xq|xqy|xquery|xql|xqm|xpath|xp|xsl|xslt|xml|rng|sch|xsd)$/i;

/** Whether a folder project shows, and so may hold, a file of this name. */
export function shownInFolder(name: string): boolean {
  return SHOWN.test(name);
}

/** Folders a folder project neither shows nor walks into. */
const HIDDEN_FOLDER = /^(\.git|\.svn|\.hg|node_modules|__MACOSX)$/i;

/** Most entries Studio walks in one folder project, and largest file it reads. */
const MAX_ENTRIES = 5000;
const MAX_FILE = 16 << 20;

/** The folder must be allowed again; `retry` needs a click from the user. */
export class FolderAccessError extends Error {
  constructor(name: string) {
    super(`Studio may not open the folder ${name} yet. Allow access to it first.`);
  }
}

/** A file changed on disk since Studio read or wrote it. */
export class ChangedOnDiskError extends Error {
  constructor(public readonly path: string) {
    super(`${path} changed on disk since Studio read it.`);
  }
}

/** Asks the user for a folder; `id` makes the browser start where the
 * last folder picked for the same purpose was. */
export async function pickFolder(id = "urdr-project"): Promise<FileSystemDirectoryHandle> {
  if (DESKTOP) return pickNativeFolder();
  if (!window.showDirectoryPicker) throw new Error("This browser cannot open folders on disk. Chrome and Edge can.");
  return window.showDirectoryPicker({ id, mode: "readwrite" });
}

/** Whether Studio may read and write the folder now. */
export async function allowed(handle: FileSystemDirectoryHandle): Promise<boolean> {
  const h = handle as Directory;
  if (typeof h.queryPermission !== "function") return true;
  return (await h.queryPermission({ mode: "readwrite" })) === "granted";
}

/** Asks the user to allow the folder again; must run from a click. */
export async function allow(handle: FileSystemDirectoryHandle): Promise<boolean> {
  const h = handle as Directory;
  if (await allowed(handle)) return true;
  if (typeof h.requestPermission !== "function") return false;
  return (await h.requestPermission({ mode: "readwrite" })) === "granted";
}

async function ready(handle: FileSystemDirectoryHandle): Promise<Directory> {
  if (!(await allowed(handle))) throw new FolderAccessError(handle.name);
  return handle as Directory;
}

/** When Studio last read or wrote each file, by its handle's folder and
 * path, as the file's last-modified time then. */
const seen = new WeakMap<FileSystemDirectoryHandle, Map<string, number>>();

function seenIn(root: FileSystemDirectoryHandle): Map<string, number> {
  let m = seen.get(root);
  if (!m) seen.set(root, (m = new Map()));
  return m;
}

function parts(path: string): string[] {
  return path.split("/").filter(Boolean);
}

async function dirOf(root: Directory, path: string, create = false): Promise<Directory> {
  let dir: Directory = root;
  for (const part of parts(path)) dir = (await dir.getDirectoryHandle(part, { create })) as Directory;
  return dir;
}

async function fileHandle(root: Directory, path: string, create = false): Promise<FileSystemFileHandle> {
  const p = parts(path);
  const name = p.pop()!;
  return (await dirOf(root, p.join("/"), create)).getFileHandle(name, { create });
}

async function exists(root: Directory, path: string): Promise<"file" | "folder" | undefined> {
  const p = parts(path);
  const name = p.pop()!;
  let dir: Directory;
  try {
    dir = await dirOf(root, p.join("/"));
  } catch {
    return undefined;
  }
  for await (const h of dir.values()) if (h.name === name) return h.kind === "file" ? "file" : "folder";
  return undefined;
}

export interface FolderEntry {
  path: string;
  updated: number;
}

/** The files the project shows and its folders, walked from the top. */
export async function walk(handle: FileSystemDirectoryHandle): Promise<{ files: FolderEntry[]; folders: string[] }> {
  const root = await ready(handle);
  const files: FolderEntry[] = [];
  const folders: string[] = [];
  let count = 0;
  const visit = async (dir: Directory, at: string) => {
    for await (const h of dir.values()) {
      if (++count > MAX_ENTRIES) throw new Error(`The folder ${handle.name} holds more than ${MAX_ENTRIES} entries, more than Studio shows.`);
      const path = at ? `${at}/${h.name}` : h.name;
      if (h.kind === "directory") {
        if (HIDDEN_FOLDER.test(h.name)) continue;
        folders.push(path);
        await visit(h as Directory, path);
      } else if (shownInFolder(h.name)) {
        const file = await (h as FileSystemFileHandle).getFile();
        files.push({ path, updated: file.lastModified });
      }
    }
  };
  await visit(root, "");
  return { files: files.sort((a, b) => a.path.localeCompare(b.path)), folders: folders.sort() };
}

/** A file's text, read as UTF-8; Studio remembers when it was changed. */
export async function read(handle: FileSystemDirectoryHandle, path: string): Promise<{ text: string; updated: number } | undefined> {
  const root = await ready(handle);
  let file: File;
  try {
    file = await (await fileHandle(root, path)).getFile();
  } catch (e) {
    if (e instanceof DOMException && (e.name === "NotFoundError" || e.name === "TypeMismatchError")) return undefined;
    throw e;
  }
  if (file.size > MAX_FILE) throw new Error(`${path} is larger than Studio opens (${MAX_FILE >> 20} MB).`);
  let text: string;
  try {
    text = new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer());
  } catch {
    throw new Error(`${path} is not UTF-8 text, so Studio does not open it.`);
  }
  seenIn(handle).set(path, file.lastModified);
  return { text: text.replace(/^﻿/, ""), updated: file.lastModified };
}

/** Writes a file. Unless `force`, refuses with {@link ChangedOnDiskError}
 * when the file changed on disk since Studio last read or wrote it. With
 * `create`, the file must not exist yet. */
export async function write(handle: FileSystemDirectoryHandle, path: string, text: string, how: { force?: boolean; create?: boolean } = {}): Promise<void> {
  const root = await ready(handle);
  const known = seenIn(handle);
  const there = await exists(root, path);
  if (there === "folder") throw new Error(`There is a folder named ${parts(path).at(-1)} there.`);
  if (how.create && there) throw new Error(`There is a file named ${parts(path).at(-1)} there.`);
  const fh = await fileHandle(root, path, true);
  if (there && !how.force) {
    const now = (await fh.getFile()).lastModified;
    const last = known.get(path);
    if (last !== undefined && now !== last) throw new ChangedOnDiskError(path);
  }
  const out = await fh.createWritable();
  await out.write(text);
  await out.close();
  known.set(path, (await fh.getFile()).lastModified);
}

export async function makeFolder(handle: FileSystemDirectoryHandle, path: string): Promise<void> {
  const root = await ready(handle);
  const there = await exists(root, path);
  if (there) throw new Error(`There is a ${there} named ${parts(path).at(-1)} there.`);
  await dirOf(root, path, true);
}

/** What in a folder the project does not show, so Studio must not lose. */
async function others(dir: Directory, at: string): Promise<string[]> {
  const out: string[] = [];
  for await (const h of dir.values()) {
    const path = at ? `${at}/${h.name}` : h.name;
    if (h.kind === "directory") {
      if (HIDDEN_FOLDER.test(h.name)) out.push(`${path}/`);
      else out.push(...(await others(h as Directory, path)));
    } else if (!shownInFolder(h.name)) out.push(path);
  }
  return out;
}

async function guard(root: Directory, path: string) {
  const kept = await others(await dirOf(root, path), path);
  if (kept.length)
    throw new Error(`${path} also holds ${kept.slice(0, 3).join(", ")}${kept.length > 3 ? ` and ${kept.length - 3} more` : ""}, which Studio does not show. Change it outside Studio.`);
}

/** Deletes a file, or a folder with everything in it. */
export async function removeEntry(handle: FileSystemDirectoryHandle, path: string): Promise<void> {
  const root = await ready(handle);
  const kind = await exists(root, path);
  if (!kind) return;
  if (kind === "folder") await guard(root, path);
  const p = parts(path);
  const name = p.pop()!;
  await (await dirOf(root, p.join("/"))).removeEntry(name, { recursive: kind === "folder" });
  for (const k of [...seenIn(handle).keys()]) if (k === path || k.startsWith(`${path}/`)) seenIn(handle).delete(k);
}

async function copyTree(from: Directory, to: Directory) {
  for await (const h of from.values()) {
    if (h.kind === "directory") await copyTree(h as Directory, (await to.getDirectoryHandle(h.name, { create: true })) as Directory);
    else {
      const out = await (await to.getFileHandle(h.name, { create: true })).createWritable();
      await out.write(await (h as FileSystemFileHandle).getFile());
      await out.close();
    }
  }
}

/** Moves or renames a file or folder: copies, then deletes the old one. */
export async function moveEntry(handle: FileSystemDirectoryHandle, from: string, to: string): Promise<void> {
  const root = await ready(handle);
  const kind = await exists(root, from);
  if (!kind) throw new Error(`${from} is no longer in the folder.`);
  if (await exists(root, to)) throw new Error(`${parts(to).at(-1)} is there already.`);
  if (kind === "file") {
    if (!shownInFolder(to)) throw new Error("A project in a folder holds XQuery, XPath, XML and XSLT files only.");
    const file = await (await fileHandle(root, from)).getFile();
    const target = await fileHandle(root, to, true);
    const out = await target.createWritable();
    await out.write(file);
    await out.close();
  } else {
    await guard(root, from);
    await copyTree(await dirOf(root, from), await dirOf(root, to, true));
  }
  const p = parts(from);
  const name = p.pop()!;
  await (await dirOf(root, p.join("/"))).removeEntry(name, { recursive: kind === "folder" });
  const known = seenIn(handle);
  for (const [k, v] of [...known]) {
    if (k === from || k.startsWith(`${from}/`)) {
      known.delete(k);
      known.set(to + k.slice(from.length), v);
    }
  }
  // The copy has a new last-modified time; it is Studio's own change.
  if (kind === "file") known.set(to, (await (await fileHandle(root, to)).getFile()).lastModified);
  else for (const k of [...known.keys()]) if (k.startsWith(`${to}/`)) known.set(k, (await (await fileHandle(root, k)).getFile()).lastModified);
}

/** What `.urdr-project.json` in a folder holds. */
export interface FolderManifest {
  urdrProject: 1;
  name?: string;
  icon?: string;
  color?: string;
  bookmarks?: Bookmark[];
  links?: Record<string, FileLink>;
  /** Where its folders are published (MOD-03). */
  publish?: PublishTarget[];
}

export async function readManifest(handle: FileSystemDirectoryHandle): Promise<FolderManifest | undefined> {
  const root = await ready(handle);
  try {
    const file = await (await root.getFileHandle(MANIFEST)).getFile();
    const parsed: unknown = JSON.parse(await file.text());
    return parsed && typeof parsed === "object" ? (parsed as FolderManifest) : undefined;
  } catch {
    return undefined;
  }
}

export async function writeManifest(handle: FileSystemDirectoryHandle, change: (m: FolderManifest) => FolderManifest): Promise<void> {
  const root = await ready(handle);
  const next = change((await readManifest(handle)) ?? { urdrProject: 1 });
  const out = await (await root.getFileHandle(MANIFEST, { create: true })).createWritable();
  await out.write(`${JSON.stringify({ ...next, urdrProject: 1 }, null, 2)}\n`);
  await out.close();
}

/** Whether the folder holds any file a project shows, or a manifest. */
export async function holdsProject(handle: FileSystemDirectoryHandle): Promise<boolean> {
  const root = await ready(handle);
  for await (const h of root.values()) if (h.name === MANIFEST) return true;
  return (await walk(handle)).files.length > 0;
}

