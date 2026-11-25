// Projects (work package ST-13, decision `studio-projects`): a user's own
// working files, kept in the browser's IndexedDB, apart from the database.
// The server never sees a project; it sees only what the user later
// chooses to store in a database, as an ordinary store.
//
// A project is a name and a list of folders; each file is one record,
// keyed by its project and its path in the project, such as
// `queries/report.xq`. A folder exists if it is listed or holds a file,
// so empty folders are kept too.
//
// A project can instead live in a folder on disk (lib/folderStore): then
// IndexedDB keeps only its record, with the folder's handle, and every
// file operation below goes to the folder.

import * as disk from "./folderStore";
import { DESKTOP } from "./app";
import { revive } from "./desktop";
import { SERVER_COLOURS } from "./servers";

/** What a file holds, and so how its tab edits and runs it. */
export type FileKind = "xquery" | "xpath" | "xml" | "xslt";

/** The icons a project can have, drawn in Studio's icon set. */
export const PROJECT_ICONS = ["book", "scroll", "letter", "map", "seal", "quill", "globe", "flask", "tree", "star", "flag", "archive", "anchor", "compass", "music", "crown"] as const;
export type ProjectIcon = (typeof PROJECT_ICONS)[number];

/** The colours a project can have: the server colours (lib/servers),
 * which read on both themes, and two more. */
export const PROJECT_COLOURS: readonly { name: string; value: string }[] = [
  ...SERVER_COLOURS,
  { name: "Rose", value: "#a63d5a" },
  { name: "Slate", value: "#4f5d63" },
];

export interface Project {
  id: string;
  name: string;
  icon: ProjectIcon;
  /** One of {@link PROJECT_COLOURS}. */
  color: string;
  /** Folders, as paths without a trailing slash, such as `queries/old`. */
  folders: string[];
  /** Shortcuts to databases, collections and documents (ST-D17). */
  bookmarks: Bookmark[];
  /**
   * Whether the server may download schemas on plain `http:` for this
   * project's documents, as the user answered when first asked
   * (decision `schema-sources`); undefined until asked.
   */
  httpSchemas?: "allowed" | "refused";
  created: number;
  updated: number;
  /** The folder on disk the project lives in, if it lives in one; its
   * folders are then the folder's, and {@link folders} is empty. */
  folder?: { handle: FileSystemDirectoryHandle; name: string };
  /** Where its folders are published (MOD-03), for a project kept in the
   * browser; a folder project keeps them in its `.urdr-project.json`. */
  publish?: PublishTarget[];
}

/**
 * A project folder mapped to a collection, to publish with one click
 * (work package MOD-03, decision `module-imports`): each file under
 * `folder` is stored at its path below `collection`. What was published
 * is remembered per file, so the next publish sends only new and changed
 * files, each checked against the version it left in the database.
 */
export interface PublishTarget {
  /** The project folder, without a trailing slash; empty for the whole project. */
  folder: string;
  database: string;
  /** The collection path; empty for the database's top level. */
  collection: string;
  /** Each published file, by its path inside {@link folder}. */
  published: Record<string, PublishedFile>;
}

/** What the last publish of a file left in the database. */
export interface PublishedFile {
  /** The stored document's version then. */
  version: string;
  /** A hash of the file's text then, to tell whether it changed since. */
  hash: string;
}

/** A project file without its text, as a listing gives it. */
export interface FileInfo {
  path: string;
  updated: number;
  link?: FileLink;
}

/** A shortcut from a project to a place in a database. Only its place is
 * kept: the item is read live when opened (ST-D19). */
export interface Bookmark {
  kind: "database" | "collection" | "document";
  database: string;
  /** Empty for a database. */
  path: string;
}

/** The stored document a project file is linked to (ST-D16), with the
 * version Studio last read or saved, which a save is checked against. */
export interface FileLink {
  database: string;
  path: string;
  version?: string;
}

export interface ProjectFile {
  project: string;
  path: string;
  text: string;
  updated: number;
  link?: FileLink;
}

/** A project file as a workbench tab names it. */
export interface FileRef {
  project: string;
  path: string;
}

const DB = "urdr-studio";
const VERSION = 1;
const PROJECTS = "projects";
const FILES = "files";

/** The extensions Studio gives a new file of each kind. */
export const EXTENSION: Record<FileKind, string> = { xquery: "xq", xpath: "xpath", xml: "xml", xslt: "xsl" };

/** The kind of a file, by its name's extension; XML for any other. */
export function fileKind(path: string): FileKind {
  const ext = path.slice(path.lastIndexOf(".") + 1).toLowerCase();
  if (["xq", "xqy", "xquery", "xql", "xqm"].includes(ext)) return "xquery";
  if (["xpath", "xp"].includes(ext)) return "xpath";
  if (["xsl", "xslt"].includes(ext)) return "xslt";
  return "xml";
}

/** What a new file of each kind starts with. */
export function starter(kind: FileKind): string {
  switch (kind) {
    case "xquery":
      return 'xquery version "3.1";\n\n';
    case "xpath":
      return "";
    case "xml":
      return '<?xml version="1.0" encoding="UTF-8"?>\n<root/>\n';
    case "xslt":
      return [
        '<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">',
        '  <xsl:mode on-no-match="shallow-copy"/>',
        "</xsl:stylesheet>",
        "",
      ].join("\n");
  }
}

/** What Studio can make: every kind it edits, with the schema languages
 * as kinds of their own. The same list is offered by a project's New
 * file, the tab bar's + and Browse's New document. */
export type NewKind = "xquery" | "xpath" | "xml" | "xslt" | "rng" | "sch" | "xsd";

export interface NewKindInfo {
  value: NewKind;
  /** Its name, short enough for a segmented control. */
  label: string;
  /** Its name in a menu or a hint. */
  long: string;
  ext: string;
  /** The kind of file it is, which says how its tab edits and runs it. */
  file: FileKind;
  /** A schema, offered under Schema. */
  schema?: boolean;
}

export const NEW_KINDS: NewKindInfo[] = [
  { value: "xquery", label: "XQuery", long: "XQuery", ext: "xq", file: "xquery" },
  { value: "xpath", label: "XPath", long: "XPath", ext: "xpath", file: "xpath" },
  { value: "xml", label: "XML", long: "XML document", ext: "xml", file: "xml" },
  { value: "xslt", label: "XSLT", long: "XSLT stylesheet", ext: "xsl", file: "xslt" },
  { value: "rng", label: "RELAX NG", long: "RELAX NG schema", ext: "rng", file: "xml", schema: true },
  { value: "sch", label: "Schematron", long: "Schematron schema", ext: "sch", file: "xml", schema: true },
  { value: "xsd", label: "XML Schema", long: "XML Schema", ext: "xsd", file: "xml", schema: true },
];

/** The kind a name's extension makes, or undefined for none Studio knows. */
export function newKindOf(name: string): NewKind | undefined {
  const dot = name.lastIndexOf(".");
  if (dot <= 0) return undefined;
  const ext = name.slice(dot + 1).toLowerCase();
  const exact = NEW_KINDS.find((k) => k.ext === ext);
  if (exact) return exact.value;
  return fileKind(name);
}

/** What a new file of this name starts with, by its extension: a schema
 * gets its language's skeleton, anything else its kind's. */
export function starterFor(name: string): string {
  switch (newKindOf(name)) {
    case "rng":
      return [
        '<?xml version="1.0" encoding="UTF-8"?>',
        '<grammar xmlns="http://relaxng.org/ns/structure/1.0" datatypeLibrary="http://www.w3.org/2001/XMLSchema-datatypes">',
        "  <start>",
        '    <element name="root">',
        "      <empty/>",
        "    </element>",
        "  </start>",
        "</grammar>",
        "",
      ].join("\n");
    case "sch":
      return [
        '<?xml version="1.0" encoding="UTF-8"?>',
        '<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt2">',
        "  <pattern>",
        '    <rule context="/*">',
        '      <assert test="true()">Say what must hold here.</assert>',
        "    </rule>",
        "  </pattern>",
        "</schema>",
        "",
      ].join("\n");
    case "xsd":
      return [
        '<?xml version="1.0" encoding="UTF-8"?>',
        '<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" elementFormDefault="qualified">',
        '  <xs:element name="root"/>',
        "</xs:schema>",
        "",
      ].join("\n");
    default:
      return starter(fileKind(name));
  }
}

/** How the guides and messages name each kind. */
export const KIND_NAME: Record<FileKind, string> = { xquery: "XQuery", xpath: "XPath", xml: "XML", xslt: "XSLT" };

const XSLT_NS = "http://www.w3.org/1999/XSL/Transform";
const XSD_NS = "http://www.w3.org/2001/XMLSchema";

/** What a file's text plainly is, from how it starts: XML (a stylesheet,
 * a schema or any other document), a query, or undefined when it could be
 * either, as a query that is an element constructor could. */
function looksLike(text: string): { kind: FileKind; what: string; ext: string } | undefined {
  const t = text.replace(/^﻿/, "");
  if (!t.trim()) return undefined;
  // The root element's name, after any declaration, comments, processing
  // instructions and doctype.
  const root = /^\s*(?:(?:<\?[\s\S]*?\?>|<!--[\s\S]*?-->|<!DOCTYPE[^>[]*(?:\[[\s\S]*?\])?\s*>)\s*)*<([A-Za-z_][\w.:-]*)/i.exec(t)?.[1];
  const local = root?.slice(root.indexOf(":") + 1);
  if (root && (local === "stylesheet" || local === "transform") && t.includes(XSLT_NS)) return { kind: "xslt", what: "an XSLT stylesheet", ext: "xsl" };
  if (root && local === "schema" && t.includes(XSD_NS)) return { kind: "xml", what: "an XML Schema", ext: "xsd" };
  // A query cannot start with an XML declaration or a doctype.
  if (/^\s*(?:<\?xml\s|<!DOCTYPE\s)/i.test(t)) return { kind: "xml", what: "an XML document", ext: "xml" };
  if (!t.trimStart().startsWith("<")) return { kind: "xquery", what: "a query", ext: "xq" };
  return undefined;
}

/**
 * Why a file's text does not fit the kind its name gives it, or undefined
 * when it does or could. Studio edits and runs a file by its extension
 * (decision ST-D25), so a schema renamed from .xsd to .xq opens as XQuery;
 * this is what says so.
 */
export function kindMismatch(path: string, text: string): string | undefined {
  const kind = fileKind(path);
  const seen = looksLike(text);
  const ending = path.lastIndexOf(".") > path.lastIndexOf("/") ? `.${path.slice(path.lastIndexOf(".") + 1)}` : "";
  const treated = `Studio treats it as ${KIND_NAME[kind]} by its name${ending ? `, which ends in ${ending}` : ""}`;
  if (kind === "xquery" || kind === "xpath") {
    if (!seen || seen.kind === "xquery") return undefined;
    return `This text looks like ${seen.what}, but ${treated}. Rename it to end in .${seen.ext} to edit it as ${seen.kind === "xslt" ? "a stylesheet" : "XML"}.`;
  }
  if (kind === "xslt") {
    if (seen?.kind === "xquery") return `This text looks like a query, not a stylesheet, but ${treated}. Rename it to end in .xq to run it as XQuery.`;
    if (text.trim() && !text.includes(XSLT_NS)) return `This text does not look like an XSLT stylesheet, but ${treated}. A stylesheet's root is xsl:stylesheet, in the XSLT namespace.`;
    return undefined;
  }
  if (seen?.kind === "xquery") return `This text looks like a query, not XML, but ${treated}. Rename it to end in .xq to run it as XQuery.`;
  return undefined;
}

/** The file a project's settings travel in, in a zip or a folder on disk:
 * its icon, colour, bookmarks, links and publish targets. */
export const MANIFEST = ".urdr-project.json";

/** Why a name cannot be a file or folder name, or undefined if it can. */
export function badName(name: string): string | undefined {
  if (!name.trim()) return "Give it a name.";
  if (name === MANIFEST) return "That name is kept for the project's own settings.";
  if (name !== name.trim()) return "A name cannot start or end with a space.";
  if (/[/\\]/.test(name)) return "A name cannot hold / or \\.";
  if (name === "." || name === "..") return "That name is taken by the folder itself.";
  return undefined;
}

/** `parent/name`, or `name` at the top. */
export function join(parent: string, name: string): string {
  return parent ? `${parent}/${name}` : name;
}

export function parentOf(path: string): string {
  const cut = path.lastIndexOf("/");
  return cut < 0 ? "" : path.slice(0, cut);
}

export function nameOf(path: string): string {
  return path.slice(path.lastIndexOf("/") + 1);
}

/** Whether `path` is `folder` or inside it. */
export function within(path: string, folder: string): boolean {
  return path === folder || path.startsWith(`${folder}/`);
}

let opened: Promise<IDBDatabase> | undefined;

function open(): Promise<IDBDatabase> {
  opened ??= new Promise((resolve, reject) => {
    const req = indexedDB.open(DB, VERSION);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(PROJECTS)) db.createObjectStore(PROJECTS, { keyPath: "id" });
      if (!db.objectStoreNames.contains(FILES)) db.createObjectStore(FILES, { keyPath: ["project", "path"] }).createIndex("project", "project");
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => {
      opened = undefined;
      reject(req.error ?? new Error("The browser refused Studio's project storage."));
    };
  });
  return opened;
}

function done<T>(req: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

function finished(tx: IDBTransaction): Promise<void> {
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
    tx.onabort = () => reject(tx.error ?? new Error("The change to the project was not kept."));
  });
}

/** Runs `f` in one read-write transaction over both stores. */
async function write(f: (projects: IDBObjectStore, files: IDBObjectStore) => void | Promise<void>): Promise<void> {
  const db = await open();
  const tx = db.transaction([PROJECTS, FILES], "readwrite");
  const end = finished(tx);
  try {
    await f(tx.objectStore(PROJECTS), tx.objectStore(FILES));
  } catch (e) {
    // Nothing of a refused change is kept.
    end.catch(() => {});
    try {
      tx.abort();
    } catch {
      // Already over.
    }
    throw e;
  }
  await end;
  changed();
}

const listeners = new Set<() => void>();

/** Calls `f` after every change to any project; returns the unsubscribe. */
export function onProjects(f: () => void): () => void {
  listeners.add(f);
  return () => listeners.delete(f);
}

function changed() {
  for (const f of listeners) f();
}

/** Asks the browser to keep Studio's storage when space runs low, once. */
let persisted = false;
function persist() {
  if (persisted) return;
  persisted = true;
  void navigator.storage?.persist?.().catch(() => {});
}

/** A project as stored, with an icon and colour it may lack. */
function clean(p: Project): Project {
  return {
    ...p,
    icon: PROJECT_ICONS.includes(p.icon) ? p.icon : "book",
    color: PROJECT_COLOURS.some((c) => c.value === p.color) ? p.color : PROJECT_COLOURS[0]!.value,
    folders: Array.isArray(p.folders) ? p.folders : [],
    bookmarks: Array.isArray(p.bookmarks) ? p.bookmarks : [],
    ...(p.publish ? { publish: cleanTargets(p.publish) } : {}),
    // The desktop app's folder handles come back from IndexedDB as plain
    // records (`desktop.ts`).
    ...(p.folder && DESKTOP ? { folder: { ...p.folder, handle: revive(p.folder.handle) } } : {}),
  };
}

export async function listProjects(): Promise<Project[]> {
  const db = await open();
  const all = await done(db.transaction(PROJECTS).objectStore(PROJECTS).getAll() as IDBRequest<Project[]>);
  return all.map(clean).sort((a, b) => a.name.localeCompare(b.name));
}

export async function getProject(id: string): Promise<Project | undefined> {
  const db = await open();
  const p = await done(db.transaction(PROJECTS).objectStore(PROJECTS).get(id) as IDBRequest<Project | undefined>);
  return p && clean(p);
}

/** The first colour no project uses yet, or the first one. */
export function freeProjectColour(list: Project[]): string {
  return (PROJECT_COLOURS.find((c) => !list.some((p) => p.color === c.value)) ?? PROJECT_COLOURS[0]!).value;
}

/** Each folder project's handle, read once: Studio remembers per handle
 * when it last read each file (lib/folderStore), and every read from
 * IndexedDB gives a new handle object. */
const handles = new Map<string, FileSystemDirectoryHandle>();

/** The project's folder on disk, if it lives in one. */
async function folderOf(id: string): Promise<FileSystemDirectoryHandle | undefined> {
  const known = handles.get(id);
  if (known) return known;
  const handle = (await getProject(id))?.folder?.handle;
  if (handle) handles.set(id, handle);
  return handle;
}

async function linksIn(handle: FileSystemDirectoryHandle): Promise<Record<string, FileLink>> {
  const links = (await disk.readManifest(handle))?.links;
  return links && typeof links === "object" ? links : {};
}

/** Publish targets as read from a manifest or a record, with any that are
 * not well-formed left out. */
export function cleanTargets(v: unknown): PublishTarget[] {
  if (!Array.isArray(v)) return [];
  const out: PublishTarget[] = [];
  for (const t of v as Partial<PublishTarget>[]) {
    if (!t || typeof t !== "object" || typeof t.folder !== "string" || typeof t.database !== "string" || !t.database || typeof t.collection !== "string") continue;
    if (out.some((o) => o.folder === t.folder)) continue;
    const published: Record<string, PublishedFile> = {};
    if (t.published && typeof t.published === "object")
      for (const [k, f] of Object.entries(t.published)) if (f && typeof f.version === "string" && typeof f.hash === "string") published[k] = { version: f.version, hash: f.hash };
    out.push({ folder: t.folder, database: t.database, collection: t.collection.replace(/^\/+|\/+$/g, ""), published });
  }
  return out.sort((a, b) => a.folder.localeCompare(b.folder));
}

/** A project's files without their text, its folders, and where its
 * folders are published. */
export async function listEntries(project: Project): Promise<{ files: FileInfo[]; folders: string[]; targets: PublishTarget[] }> {
  if (project.folder) {
    const handle = (await folderOf(project.id)) ?? project.folder.handle;
    const [{ files, folders }, m] = await Promise.all([disk.walk(handle), disk.readManifest(handle)]);
    const links = m?.links && typeof m.links === "object" ? m.links : {};
    return { files: files.map((f) => (links[f.path] ? { ...f, link: links[f.path] } : f)), folders, targets: cleanTargets(m?.publish) };
  }
  const files = await listFiles(project.id);
  return { files: files.map(({ path, updated, link }) => (link ? { path, updated, link } : { path, updated })), folders: project.folders, targets: project.publish ?? [] };
}

/** Where a project's folders are published (MOD-03). */
export async function listTargets(project: string): Promise<PublishTarget[]> {
  const handle = await folderOf(project);
  if (handle) return cleanTargets((await disk.readManifest(handle))?.publish);
  return (await getProject(project))?.publish ?? [];
}

/** Changes a project's publish targets, in its record or, for a folder
 * project, in its `.urdr-project.json`. */
async function retarget(project: string, f: (targets: PublishTarget[]) => PublishTarget[]): Promise<void> {
  const handle = await folderOf(project);
  if (handle) {
    await disk.writeManifest(handle, (m) => {
      const next = f(cleanTargets(m.publish));
      const { publish: _, ...rest } = m;
      return next.length ? { ...rest, publish: next } : rest;
    });
    await touched(project);
    return;
  }
  await write(async (projects) => {
    await touch(projects, project, (p) => {
      const next = f(cleanTargets(p.publish));
      const { publish: _, ...rest } = p;
      return next.length ? { ...rest, publish: next } : rest;
    });
  });
}

/** Maps a project folder to a collection, or changes where it goes. A
 * target that moves to another place starts over: nothing counts as
 * published there yet. */
export async function setTarget(project: string, target: Omit<PublishTarget, "published">): Promise<void> {
  const collection = target.collection.replace(/^\/+|\/+$/g, "");
  await retarget(project, (list) => {
    const old = list.find((t) => t.folder === target.folder);
    const same = old && old.database === target.database && old.collection === collection;
    const next: PublishTarget = { folder: target.folder, database: target.database, collection, published: same ? old.published : {} };
    return [...list.filter((t) => t.folder !== target.folder), next].sort((a, b) => a.folder.localeCompare(b.folder));
  });
}

/** Stops publishing a folder. Nothing in the database changes. */
export async function removeTarget(project: string, folder: string): Promise<void> {
  await retarget(project, (list) => list.filter((t) => t.folder !== folder));
}

/** Records what a publish stored: each file's new version and hash, or
 * undefined to forget a file. */
export async function recordPublished(project: string, folder: string, files: Record<string, PublishedFile | undefined>): Promise<void> {
  await retarget(project, (list) =>
    list.map((t) => {
      if (t.folder !== folder) return t;
      const published = { ...t.published };
      for (const [k, v] of Object.entries(files)) {
        if (v) published[k] = v;
        else delete published[k];
      }
      return { ...t, published };
    }),
  );
}

/** Targets after `from` moved to `to`: a target in it moves along, still
 * publishing to the same place. A file that moved keeps no record: it is
 * new at its new path, which is another document. */
function movedTargets(list: PublishTarget[], from: string, to: string): PublishTarget[] {
  return list.map((t) => (t.folder && within(t.folder, from) ? { ...t, folder: to + t.folder.slice(from.length) } : t)).sort((a, b) => a.folder.localeCompare(b.folder));
}

/** Targets after `path` was deleted: a target in it goes too. */
function removedTargets(list: PublishTarget[], path: string): PublishTarget[] {
  return list.filter((t) => !(t.folder && within(t.folder, path)));
}

/** A path inside `folder`, relative to it. */
export function relative(folder: string, path: string): string {
  return folder ? path.slice(folder.length + 1) : path;
}

export async function listFiles(project: string): Promise<ProjectFile[]> {
  const handle = await folderOf(project);
  if (handle) {
    const [{ files }, links] = await Promise.all([disk.walk(handle), linksIn(handle)]);
    const out: ProjectFile[] = [];
    for (const f of files) {
      const read = await disk.read(handle, f.path);
      if (!read) continue;
      const file: ProjectFile = { project, path: f.path, text: read.text, updated: read.updated };
      if (links[f.path]) file.link = links[f.path];
      out.push(file);
    }
    return out;
  }
  const db = await open();
  const all = await done(db.transaction(FILES).objectStore(FILES).index("project").getAll(project) as IDBRequest<ProjectFile[]>);
  return all.sort((a, b) => a.path.localeCompare(b.path));
}

export async function readFile(ref: FileRef): Promise<ProjectFile | undefined> {
  const handle = await folderOf(ref.project);
  if (handle) {
    const read = await disk.read(handle, ref.path);
    if (!read) return undefined;
    const link = (await linksIn(handle))[ref.path];
    return { project: ref.project, path: ref.path, text: read.text, updated: read.updated, ...(link ? { link } : {}) };
  }
  const db = await open();
  return done(db.transaction(FILES).objectStore(FILES).get([ref.project, ref.path]) as IDBRequest<ProjectFile | undefined>);
}

export async function createProject(name: string, icon: ProjectIcon, color: string): Promise<Project> {
  persist();
  const now = Date.now();
  const id = typeof crypto.randomUUID === "function" ? crypto.randomUUID() : `${now}-${Math.random().toString(36).slice(2)}`;
  const project: Project = { id, name, icon, color, folders: [], bookmarks: [], created: now, updated: now };
  await write((projects) => void projects.add(project));
  return project;
}

/** What an imported project brings: its settings, files and folders. */
export interface ProjectContent {
  name: string;
  icon: ProjectIcon;
  color: string;
  bookmarks: Bookmark[];
  folders: string[];
  files: { path: string; text: string; updated: number; link?: FileLink }[];
  publish?: PublishTarget[];
}

/** Creates a project with its files, all in one step: if any part is
 * refused, nothing is kept. */
export async function createProjectWith(content: ProjectContent): Promise<Project> {
  persist();
  const now = Date.now();
  const id = typeof crypto.randomUUID === "function" ? crypto.randomUUID() : `${now}-${Math.random().toString(36).slice(2)}`;
  const project = clean({
    id,
    name: content.name,
    icon: content.icon,
    color: content.color,
    folders: [...new Set(content.folders)].sort(),
    bookmarks: content.bookmarks,
    ...(content.publish?.length ? { publish: content.publish } : {}),
    created: now,
    updated: now,
  });
  await write((projects, files) => {
    projects.add(project);
    for (const f of content.files) {
      const record: ProjectFile = { project: id, path: f.path, text: f.text, updated: f.updated };
      if (f.link) record.link = f.link;
      files.add(record);
    }
  });
  return project;
}

/** Changes a project's name, icon, colour or answer on plain http schemas. */
export async function updateProject(id: string, change: Partial<Pick<Project, "name" | "icon" | "color" | "httpSchemas">>): Promise<void> {
  await write(async (projects) => {
    const p = await done(projects.get(id) as IDBRequest<Project | undefined>);
    if (p) projects.put({ ...p, ...change, updated: Date.now() });
  });
  await mirror(id);
}

/** Writes a folder project's settings into its `.urdr-project.json`, so
 * they travel with the folder. A folder Studio may not open now gets them
 * at its next change. */
async function mirror(id: string): Promise<void> {
  const p = await getProject(id);
  if (!p?.folder || !(await disk.allowed(p.folder.handle))) return;
  await disk.writeManifest(p.folder.handle, (m) => ({ ...m, name: p.name, icon: p.icon, color: p.color, bookmarks: p.bookmarks }));
}

async function relink(handle: FileSystemDirectoryHandle, f: (links: Record<string, FileLink>) => Record<string, FileLink>): Promise<void> {
  await disk.writeManifest(handle, (m) => ({ ...m, links: f(m.links && typeof m.links === "object" ? m.links : {}) }));
}

/** After a change in a folder project: it counts as changed now. */
async function touched(id: string): Promise<void> {
  await write(async (projects) => {
    await touch(projects, id);
  });
}

/** Opens a folder on disk as a project, or finds the project it is
 * already. Its `.urdr-project.json`, if any, gives its settings. */
export async function openFolderProject(handle: FileSystemDirectoryHandle): Promise<Project> {
  for (const p of await listProjects()) if (p.folder && (await p.folder.handle.isSameEntry(handle))) return p;
  persist();
  const m = await disk.readManifest(handle);
  const now = Date.now();
  const id = typeof crypto.randomUUID === "function" ? crypto.randomUUID() : `${now}-${Math.random().toString(36).slice(2)}`;
  const project = clean({
    id,
    name: (typeof m?.name === "string" && m.name.trim()) || handle.name,
    icon: (m?.icon ?? "book") as ProjectIcon,
    color: m?.color ?? PROJECT_COLOURS[0]!.value,
    folders: [],
    bookmarks: Array.isArray(m?.bookmarks) ? m.bookmarks.filter((b) => b && typeof b.database === "string" && typeof b.path === "string") : [],
    created: now,
    updated: now,
    folder: { handle, name: handle.name },
  });
  await write((projects) => void projects.add(project));
  handles.set(id, handle);
  return project;
}

/** Moves a project kept in the browser into an empty folder on disk: its
 * files are written there first, and only then dropped from the browser,
 * so a failure halfway loses nothing. */
export async function moveToFolder(id: string, handle: FileSystemDirectoryHandle): Promise<void> {
  const p = await getProject(id);
  if (!p) throw new Error("The project is gone.");
  if (p.folder) throw new Error(`${p.name} is in a folder already.`);
  if (await disk.holdsProject(handle)) throw new Error(`The folder ${handle.name} holds project files already. Pick an empty folder, or open this one as a project.`);
  const files = await listFiles(id);
  const odd = files.filter((f) => !disk.shownInFolder(f.path));
  if (odd.length) throw new Error(`A project in a folder holds XQuery, XPath, XML and XSLT files only; rename ${odd.map((f) => f.path).join(", ")} first.`);
  for (const d of p.folders) await disk.makeFolder(handle, d).catch(() => {});
  for (const f of files) await disk.write(handle, f.path, f.text, { create: true });
  const links: Record<string, FileLink> = {};
  for (const f of files) if (f.link) links[f.path] = f.link;
  const publish = p.publish?.length ? { publish: p.publish } : {};
  await disk.writeManifest(handle, () => ({ urdrProject: 1, name: p.name, icon: p.icon, color: p.color, bookmarks: p.bookmarks, links, ...publish }));
  await write(async (projects, store) => {
    const now = await done(projects.get(id) as IDBRequest<Project | undefined>);
    if (!now) throw new Error("The project is gone.");
    // Its publish targets are in the folder now, with the rest.
    const { publish: _, ...rest } = now;
    projects.put({ ...rest, folders: [], folder: { handle, name: handle.name }, updated: Date.now() });
    handles.set(id, handle);
    const keys = await done(store.index("project").getAllKeys(id));
    for (const k of keys) store.delete(k);
  });
}

/** Asks again for a folder project's folder, from a click; true if allowed. */
export async function allowFolder(project: Project): Promise<boolean> {
  if (!project.folder) return true;
  const ok = await disk.allow((await folderOf(project.id)) ?? project.folder.handle);
  if (ok) changed();
  return ok;
}

/** How many files each project holds. */
export async function countFiles(): Promise<Map<string, number>> {
  const db = await open();
  const keys = await done(db.transaction(FILES).objectStore(FILES).getAllKeys());
  const n = new Map<string, number>();
  for (const k of keys) {
    const project = (k as [string, string])[0];
    n.set(project, (n.get(project) ?? 0) + 1);
  }
  return n;
}

const OPEN = "urdr-studio.open-project";

/** The project open in the query workbench, if any. */
export function openProjectId(): string | undefined {
  return localStorage.getItem(OPEN) ?? undefined;
}

export function setOpenProjectId(id: string | undefined): void {
  if (id) localStorage.setItem(OPEN, id);
  else localStorage.removeItem(OPEN);
}

/** Deletes a project and every file in it. */
export async function deleteProject(id: string): Promise<void> {
  handles.delete(id);
  await write(async (projects, files) => {
    projects.delete(id);
    const keys = await done(files.index("project").getAllKeys(id));
    for (const k of keys) files.delete(k);
  });
}

async function touch(projects: IDBObjectStore, id: string, f: (p: Project) => Project = (p) => p) {
  const p = await done(projects.get(id) as IDBRequest<Project | undefined>);
  if (!p) throw new Error("The project is gone.");
  projects.put({ ...f(p), updated: Date.now() });
}

/** Writes a file's text, creating the file if it is new. In a folder, a
 * file changed on disk since Studio read it is not overwritten unless
 * `force` ({@link disk.ChangedOnDiskError}). */
export async function writeFile(ref: FileRef, text: string, how: { force?: boolean } = {}): Promise<void> {
  persist();
  const handle = await folderOf(ref.project);
  if (handle) {
    await disk.write(handle, ref.path, text, how);
    await touched(ref.project);
    return;
  }
  await write(async (projects, files) => {
    await touch(projects, ref.project);
    // A file keeps its link to a stored document.
    const old = await done(files.get([ref.project, ref.path]) as IDBRequest<ProjectFile | undefined>);
    files.put({ ...old, project: ref.project, path: ref.path, text, updated: Date.now() } satisfies ProjectFile);
  });
}

/** Links a file to a stored document, or unlinks it (undefined). With
 * `text`, the file's text changes in the same step, such as to the stored
 * document's when it is copied in. */
export async function setLink(ref: FileRef, link: FileLink | undefined, text?: string): Promise<void> {
  const handle = await folderOf(ref.project);
  if (handle) {
    if (text !== undefined) await disk.write(handle, ref.path, text, { force: true });
    await relink(handle, (links) => {
      const next = { ...links };
      if (link) next[ref.path] = link;
      else delete next[ref.path];
      return next;
    });
    await touched(ref.project);
    return;
  }
  await write(async (projects, files) => {
    const old = await done(files.get([ref.project, ref.path]) as IDBRequest<ProjectFile | undefined>);
    if (!old && text === undefined) throw new Error(`${nameOf(ref.path)} is no longer in the project.`);
    await touch(projects, ref.project);
    const f: ProjectFile = { project: ref.project, path: ref.path, text: text ?? old!.text, updated: Date.now() };
    if (link) f.link = link;
    files.put(f);
  });
}

/** Adds a bookmark, once. */
export async function addBookmark(project: string, b: Bookmark): Promise<void> {
  await write(async (projects) => {
    await touch(projects, project, (p) => {
      const list = Array.isArray(p.bookmarks) ? p.bookmarks : [];
      return list.some((x) => sameBookmark(x, b)) ? p : { ...p, bookmarks: [...list, b] };
    });
  });
  await mirror(project);
}

export async function removeBookmark(project: string, b: Bookmark): Promise<void> {
  await write(async (projects) => {
    await touch(projects, project, (p) => ({ ...p, bookmarks: (p.bookmarks ?? []).filter((x) => !sameBookmark(x, b)) }));
  });
  await mirror(project);
}

export function sameBookmark(a: Bookmark, b: Bookmark): boolean {
  return a.kind === b.kind && a.database === b.database && a.path === b.path;
}

/** Creates a file; fails if a file or folder of that path exists. */
export async function createFile(ref: FileRef, text: string): Promise<void> {
  persist();
  const handle = await folderOf(ref.project);
  if (handle) {
    if (!disk.shownInFolder(ref.path)) throw new Error("A project in a folder holds XQuery, XPath, XML, XSLT and schema files only. Give the file one of their extensions.");
    await disk.write(handle, ref.path, text, { create: true });
    await touched(ref.project);
    return;
  }
  await write(async (projects, files) => {
    const p = await done(projects.get(ref.project) as IDBRequest<Project | undefined>);
    if (p?.folders.includes(ref.path)) throw new Error(`There is a folder named ${nameOf(ref.path)} there.`);
    if (await done(files.getKey([ref.project, ref.path]))) throw new Error(`There is a file named ${nameOf(ref.path)} there.`);
    await touch(projects, ref.project);
    files.add({ project: ref.project, path: ref.path, text, updated: Date.now() } satisfies ProjectFile);
  });
}

export async function createFolder(project: string, path: string): Promise<void> {
  const handle = await folderOf(project);
  if (handle) {
    await disk.makeFolder(handle, path);
    await touched(project);
    return;
  }
  await write(async (projects, files) => {
    if (await done(files.getKey([project, path]))) throw new Error(`There is a file named ${nameOf(path)} there.`);
    await touch(projects, project, (p) => {
      if (p.folders.includes(path)) throw new Error(`There is a folder named ${nameOf(path)} there.`);
      return { ...p, folders: [...p.folders, path].sort() };
    });
  });
}

/** Moves or renames a file or folder, with everything in a folder. */
export async function move(project: string, from: string, to: string): Promise<void> {
  if (from === to) return;
  if (within(to, from)) throw new Error("A folder cannot move into itself.");
  const handle = await folderOf(project);
  if (handle) {
    await disk.moveEntry(handle, from, to);
    await relink(handle, (links) => Object.fromEntries(Object.entries(links).map(([k, v]) => [within(k, from) ? to + k.slice(from.length) : k, v])));
    await disk.writeManifest(handle, (m) => (m.publish ? { ...m, publish: movedTargets(cleanTargets(m.publish), from, to) } : m));
    await touched(project);
    return;
  }
  await write(async (projects, files) => {
    const all = await done(files.index("project").getAll(project) as IDBRequest<ProjectFile[]>);
    const p = await done(projects.get(project) as IDBRequest<Project | undefined>);
    if (!p) throw new Error("The project is gone.");
    const taken = (path: string) => all.some((f) => f.path === path && !within(f.path, from)) || p.folders.some((f) => f === path && !within(f, from));
    const moved = (path: string) => to + path.slice(from.length);
    for (const f of all) {
      if (!within(f.path, from)) continue;
      if (taken(moved(f.path))) throw new Error(`${nameOf(moved(f.path))} is there already.`);
    }
    if (taken(to)) throw new Error(`${nameOf(to)} is there already.`);
    for (const f of all) {
      if (!within(f.path, from)) continue;
      files.delete([project, f.path]);
      files.put({ ...f, path: moved(f.path) });
    }
    const publish = p.publish ? { publish: movedTargets(cleanTargets(p.publish), from, to) } : {};
    projects.put({ ...p, ...publish, folders: p.folders.map((f) => (within(f, from) ? moved(f) : f)).sort(), updated: Date.now() });
  });
}

/** Deletes a file, or a folder with everything in it. */
export async function remove(project: string, path: string): Promise<void> {
  const handle = await folderOf(project);
  if (handle) {
    await disk.removeEntry(handle, path);
    await relink(handle, (links) => Object.fromEntries(Object.entries(links).filter(([k]) => !within(k, path))));
    await disk.writeManifest(handle, (m) => (m.publish ? { ...m, publish: removedTargets(cleanTargets(m.publish), path) } : m));
    await touched(project);
    return;
  }
  await write(async (projects, files) => {
    const all = await done(files.index("project").getAll(project) as IDBRequest<ProjectFile[]>);
    for (const f of all) if (within(f.path, path)) files.delete([project, f.path]);
    await touch(projects, project, (p) => ({ ...p, folders: p.folders.filter((f) => !within(f, path)), ...(p.publish ? { publish: removedTargets(cleanTargets(p.publish), path) } : {}) }));
  });
}

/** A project's folders and files as a tree, folders first, by name. */
export interface TreeNode {
  name: string;
  path: string;
  folder: boolean;
  children: TreeNode[];
}

export function tree(listed: string[], files: { path: string }[]): TreeNode[] {
  const root: TreeNode = { name: "", path: "", folder: true, children: [] };
  const folders = new Map<string, TreeNode>([["", root]]);
  const folder = (path: string): TreeNode => {
    let node = folders.get(path);
    if (!node) {
      node = { name: nameOf(path), path, folder: true, children: [] };
      folders.set(path, node);
      folder(parentOf(path)).children.push(node);
    }
    return node;
  };
  for (const f of listed) folder(f);
  for (const f of files) folder(parentOf(f.path)).children.push({ name: nameOf(f.path), path: f.path, folder: false, children: [] });
  const sort = (n: TreeNode) => {
    n.children.sort((a, b) => (a.folder === b.folder ? a.name.localeCompare(b.name) : a.folder ? -1 : 1));
    n.children.forEach(sort);
  };
  sort(root);
  return root.children;
}
