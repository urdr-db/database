// A project as a zip file, to share or keep (work package ST-13 part 3,
// decision `studio-projects`, ST-D18). The archive holds the project's
// files at their paths, its empty folders, and `.urdr-project.json` with
// its icon, colour, bookmarks, the links of its files to stored
// documents and where its folders are published (MOD-03). Any zip of text files imports, so a folder zipped by hand
// becomes a project too.
import {
  MANIFEST,
  PROJECT_COLOURS,
  PROJECT_ICONS,
  badName,
  cleanTargets,
  createProjectWith,
  listEntries,
  listFiles,
  parentOf,
  type Bookmark,
  type FileLink,
  type Project,
  type ProjectContent,
  type ProjectIcon,
  type PublishTarget,
} from "./projects";
import { readZip, writeZip, type ZipEntry } from "./zip";

/** What `.urdr-project.json` holds. */
interface Manifest {
  urdrProject: 1;
  name: string;
  icon: string;
  color: string;
  bookmarks: Bookmark[];
  /** Each linked file's link, by its path. */
  links: Record<string, FileLink>;
  /** Where its folders are published, if anywhere. */
  publish?: PublishTarget[];
}

/** A file name for a project's archive: its name, without characters
 * file systems refuse. */
export function zipName(project: Pick<Project, "name">): string {
  const base = project.name.replace(/[\\/:*?"<>|\u0000-\u001f]+/g, " ").trim() || "project";
  return `${base}.zip`;
}

/** The project as a zip archive. */
export async function exportProject(project: Project): Promise<Blob> {
  const [files, { folders, targets }] = await Promise.all([listFiles(project.id), listEntries(project)]);
  const utf8 = new TextEncoder();
  const links: Record<string, FileLink> = {};
  for (const f of files) if (f.link) links[f.path] = f.link;
  const manifest: Manifest = { urdrProject: 1, name: project.name, icon: project.icon, color: project.color, bookmarks: project.bookmarks, links, ...(targets.length ? { publish: targets } : {}) };
  const held = new Set(files.map((f) => parentOf(f.path)));
  // A folder that holds a file comes with it; empty ones are kept as such.
  const empty = folders.filter((d) => ![...held].some((h) => h === d || h.startsWith(`${d}/`)));
  const entries: ZipEntry[] = [
    { path: MANIFEST, data: utf8.encode(`${JSON.stringify(manifest, null, 2)}\n`), modified: project.updated },
    ...empty.map((d) => ({ path: `${d}/`, data: new Uint8Array(), modified: project.updated })),
    ...files.map((f) => ({ path: f.path, data: utf8.encode(f.text), modified: f.updated })),
  ];
  return writeZip(entries);
}

/** What importing an archive made, and what it left out. */
export interface Imported {
  project: Project;
  files: number;
  /** Paths left out, each with why. */
  skipped: { path: string; why: string }[];
}

/** Clutter other tools put in archives. */
const CLUTTER = /(^|\/)(__MACOSX|\.git)(\/|$)|(^|\/)(\.DS_Store|Thumbs\.db|desktop\.ini)$/i;

/** Reads an archive into project content, without storing anything. */
export async function readProjectZip(bytes: Uint8Array, fileName: string): Promise<{ content: ProjectContent; skipped: Imported["skipped"] }> {
  let entries = await readZip(bytes);
  const skipped: Imported["skipped"] = [];
  const clean = (path: string) => path.replace(/^(\.\/|\/)+/, "");
  entries = entries.map((e) => ({ ...e, path: clean(e.path) })).filter((e) => e.path && e.path !== "/" && !CLUTTER.test(e.path));

  // A folder zipped by hand holds one folder with everything in it.
  const tops = new Set(entries.map((e) => e.path.split("/")[0]));
  const loose = entries.some((e) => !e.path.includes("/"));
  if (tops.size === 1 && !loose) {
    const top = `${[...tops][0]}/`;
    entries = entries.map((e) => ({ ...e, path: e.path.slice(top.length) })).filter((e) => e.path);
  }

  let manifest: Partial<Manifest> = {};
  const decoder = new TextDecoder("utf-8", { fatal: true });
  const found = entries.find((e) => e.path === MANIFEST);
  if (found) {
    try {
      const parsed: unknown = JSON.parse(decoder.decode(found.data));
      if (parsed && typeof parsed === "object") manifest = parsed as Partial<Manifest>;
    } catch {
      skipped.push({ path: MANIFEST, why: "not readable, so the project's icon, colour, bookmarks, links and publish targets were left out" });
    }
  }

  const folders: string[] = [];
  const files: ProjectContent["files"] = [];
  const paths = new Set<string>();
  const badPath = (path: string) => {
    for (const part of path.split("/")) {
      const why = badName(part);
      if (why) return why;
    }
    return undefined;
  };
  for (const e of entries) {
    if (e.path === MANIFEST) continue;
    const folder = e.path.endsWith("/");
    const path = folder ? e.path.slice(0, -1) : e.path;
    const why = badPath(path);
    if (why) {
      skipped.push({ path: e.path, why: why.replace(/\.$/, "").toLowerCase() });
      continue;
    }
    if (folder) {
      folders.push(path);
      continue;
    }
    let text: string;
    try {
      text = decoder.decode(e.data);
    } catch {
      skipped.push({ path, why: "not text" });
      continue;
    }
    if (text.includes("\u0000")) {
      skipped.push({ path, why: "not text" });
      continue;
    }
    if (paths.has(path)) {
      skipped.push({ path, why: "in the archive twice" });
      continue;
    }
    paths.add(path);
    files.push({ path, text: text.replace(/^﻿/, ""), updated: e.modified });
  }
  // A path cannot be both a file and a folder.
  const asFolders = new Set([...folders, ...files.flatMap((f) => ancestors(f.path))]);
  const kept = files.filter((f) => {
    if (!asFolders.has(f.path)) return true;
    skipped.push({ path: f.path, why: "a folder of the same name is there" });
    return false;
  });

  const links = manifest.links && typeof manifest.links === "object" ? manifest.links : {};
  for (const f of kept) {
    const link = (links as Record<string, unknown>)[f.path];
    if (isLink(link)) f.link = { database: link.database, path: link.path, ...(typeof link.version === "string" && link.version ? { version: link.version } : {}) };
  }
  const icon = PROJECT_ICONS.includes(manifest.icon as ProjectIcon) ? (manifest.icon as ProjectIcon) : "book";
  const color = PROJECT_COLOURS.some((c) => c.value === manifest.color) ? manifest.color! : PROJECT_COLOURS[0]!.value;
  const name = (typeof manifest.name === "string" && manifest.name.trim()) || fileName.replace(/\.zip$/i, "").trim() || "Imported project";
  const bookmarks = Array.isArray(manifest.bookmarks) ? manifest.bookmarks.filter(isBookmark) : [];
  const publish = cleanTargets(manifest.publish);
  return { content: { name, icon, color, bookmarks, folders, files: kept, ...(publish.length ? { publish } : {}) }, skipped };
}

/** Imports an archive as a new project, all of it or nothing. */
export async function importProject(file: File): Promise<Imported> {
  const { content, skipped } = await readProjectZip(new Uint8Array(await file.arrayBuffer()), file.name);
  const project = await createProjectWith(content);
  return { project, files: content.files.length, skipped };
}

function ancestors(path: string): string[] {
  const out: string[] = [];
  for (let p = parentOf(path); p; p = parentOf(p)) out.push(p);
  return out;
}

function isLink(v: unknown): v is FileLink {
  const l = v as FileLink | undefined;
  return !!l && typeof l === "object" && typeof l.database === "string" && !!l.database && typeof l.path === "string" && !!l.path;
}

function isBookmark(v: unknown): v is Bookmark {
  const b = v as Bookmark | undefined;
  return !!b && typeof b === "object" && ["database", "collection", "document"].includes(b.kind) && typeof b.database === "string" && !!b.database && typeof b.path === "string";
}
