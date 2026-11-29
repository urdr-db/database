// The database browser (work package ST-04): the tree of databases and
// collections, opened lazily with ListCollection; the collection listing;
// the document preview with highlighting; creating and dropping databases
// and collections, uploading documents and folders, deleting documents,
// and "query this". A
// right-click on a database, collection or document lists what can be done
// with it.
import { useCallback, useEffect, useMemo, useRef, useState, type DragEvent, type MouseEvent } from "react";
import { IMPORT_BINARY_EXTENSIONS, IMPORT_XML_EXTENSIONS, exportTo, importKind } from "@urdr/client";
import type { Client, DocumentRef, ExportReport, ExportSink, ImportEntry, ImportReport, Listing, ResourceEntry } from "@urdr/client";
import type { StoredDocument } from "../lib/storage";
import { exportName, folderSink, zipSink } from "../lib/exportSink";
import { foldersSupported, pickFolder } from "../lib/folderStore";
import { ConfirmDialog, NameDialog } from "../components/Dialog";
import { NewDocumentDialog } from "../components/NewDocument";
import { AddToProjectDialog } from "../components/Projects";
import { Icon } from "../components/Icon";
import { HeadButton, PanelHead } from "../components/PanelHead";
import { MoreButton, useContextMenu, type MenuEntry } from "../components/Menu";
import { Splitter } from "../components/Splitter";
import { SchemaCheck, type CheckTarget } from "./SchemaCheck";
import { EDIT_LIMIT } from "../editor/documentEditor";
import { highlightedBlocks } from "../editor/highlight";
import { EXPLORER, explorerName, PREVIEW, useStoredSize } from "../lib/layout";
import type { Permissions } from "../lib/perms";
import { addBookmark, createFile, fileKind, getProject, listEntries, setLink, type Bookmark, type FileRef } from "../lib/projects";

/** Whether a name is an XQuery or XPath file's, which a project stores as
 * a binary resource (decision `binary-store`). */
function queryFile(name: string): boolean {
  const kind = fileKind(name);
  return kind === "xquery" || kind === "xpath";
}

/** Whether a stored resource opens in the editor: an XML document, or a
 * binary resource named as an XQuery or XPath file. The stored kind says
 * XML or not; for a binary resource, which has no content type, the name
 * says what it holds (decision `binary-store`). */
function editable(r: ResourceEntry): boolean {
  return (r.kind === "xml" || queryFile(r.name)) && r.size <= EDIT_LIMIT;
}

/** What Upload takes: XML documents, schemas and stylesheets, which are
 * stored as XML, and XQuery and XPath files, stored byte for byte. A
 * folder import takes the same, as every tool's does. */
const UPLOAD_EXTENSIONS: readonly string[] = [...IMPORT_XML_EXTENSIONS, ...IMPORT_BINARY_EXTENSIONS];
const UPLOADS = new RegExp(`\\.(${UPLOAD_EXTENSIONS.join("|")})$`, "i");

/** Skipped files that `all` would store: images, PDFs and other files,
 * not hidden ones, links or eXist-db's backup descriptors (decision
 * `import-all-files`). */
function keepable(r: ImportReport): Set<string> {
  return new Set(r.skipped.filter((p) => importKind(p) === "skip" && importKind(p, { all: true }) !== "skip"));
}

/** What a folder import did, in a sentence or two. */
function importSummary(folder: string, r: ImportReport): string {
  const n = (count: number, one: string, many: string) => `${count.toLocaleString()} ${count === 1 ? one : many}`;
  const parts = [`Imported ${folder}: stored ${n(r.stored, "document", "documents")} (${formatSize(r.bytes)})`];
  if (r.collections > 0) parts.push(`created ${n(r.collections, "collection", "collections")}`);
  if (r.indexes > 0) parts.push(`declared ${n(r.indexes, "full-text or range index", "full-text and range indexes")} from the export`);
  const others = keepable(r).size;
  if (others > 0) parts.push(`skipped ${n(others, "file", "files")} that ${others === 1 ? "is" : "are"} not XML, a schema, a stylesheet or a query`);
  const left = r.skipped.length - others;
  if (left > 0) parts.push(`left out ${n(left, "hidden file, link or eXist-db backup file", "hidden files, links or eXist-db backup files")}`);
  let text = `${parts.join(", ")}.`;
  if (r.buildLeftToServer) text += " The server builds the value index once the database is idle; queries give the same answers meanwhile, more slowly.";
  if (r.failed.length > 0) {
    const shown = r.failed.slice(0, 5).map((f) => `${f.path || folder}: ${f.error.message}`);
    text += ` ${n(r.failed.length, "file", "files")} failed. ${shown.join("; ")}${r.failed.length > 5 ? "; …" : ""}`;
  }
  return text;
}

/** One line on what an export wrote, as `urdr export` prints it. */
export function exportSummary(r: ExportReport): string {
  const n = (count: number, one: string, many: string) => `${count.toLocaleString()} ${count === 1 ? one : many}`;
  let text = `Exported ${n(r.documents, "document", "documents")}, ${n(r.binaries, "binary resource", "binary resources")} and ${n(r.collections, "collection", "collections")} (${formatSize(r.bytes)}) to ${r.folder}`;
  if (r.indexes > 0) text += `, with ${n(r.indexes, "full-text or range index", "full-text and range indexes")}, which an import declares again`;
  text += ".";
  if (r.renamed.length > 0) text += ` ${n(r.renamed.length, "name was", "names were")} written another way, as files cannot hold ${r.renamed.length === 1 ? "it" : "them"}; urdr-export.json keeps the stored names.`;
  if (!r.oneMoment) text += " This server cannot read everything at one moment, so changes made during the export may show in part.";
  if (r.missed.length > 0) text += ` ${n(r.missed.length, "document was", "documents were")} deleted while the export ran.`;
  return text;
}

/** Previews show at most this many bytes of a document. */
export const PREVIEW_BYTES = 512 * 1024;

interface Place {
  database: string;
  /** Collection path; empty for the database's top level. */
  path: string;
}

type Modal =
  | { kind: "new-database" }
  | { kind: "new-collection"; place: Place }
  | { kind: "new-document"; place: Place }
  | { kind: "drop"; place: Place }
  | { kind: "delete"; ref: DocumentRef }
  | { kind: "compact"; database: string }
  | { kind: "defer"; place: Place }
  | { kind: "add-to-project"; place: Bookmark }
  | undefined;

/** A database or collection as a project lists it. */
const placeBookmark = (p: Place): Bookmark => ({ kind: p.path ? "collection" : "database", database: p.database, path: p.path });
const key = (p: Place) => `${p.database}\u0000${p.path}`;
const last = (path: string) => path.slice(path.lastIndexOf("/") + 1);
const join = (path: string, name: string) => (path ? `${path}/${name}` : name);
const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
const parentOf = (p: Place): Place => ({ database: p.database, path: p.path.includes("/") ? p.path.slice(0, p.path.lastIndexOf("/")) : "" });
/** A collection's or document's name as `collection()` and `doc()` take it. */
const uri = (database: string, path: string) => [database, path].filter(Boolean).join("/");

async function downloadDocument(client: Client, ref: DocumentRef, entry: ResourceEntry) {
  const bytes = await client.retrieveDocument(ref.database, ref.path);
  const url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: entry.kind === "xml" ? "application/xml" : "application/octet-stream" }));
  Object.assign(document.createElement("a"), { href: url, download: entry.name }).click();
  URL.revokeObjectURL(url);
}

export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

const formatDate = (d: Date) =>
  d.toLocaleString(undefined, { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit" });

export interface BrowseProps {
  client: Client;
  perms: Permissions;
  onQuery(text: string, context: DocumentRef | null): void;
  /** Makes a document the context of the current query tab. */
  onContext(ref: DocumentRef): void;
  /** Opens a document in a document tab of the workbench; a stored query
   * file (`binary`) in a tab that runs it. */
  onEdit(ref: StoredDocument): void;
  /** Opens a new stylesheet tab over a source document. */
  onTransform(source: DocumentRef): void;
  /** A database or collection to show, such as Home's Browse button or the
   * search asks for, and a document in it to preview. */
  goto?: { database: string; path?: string; document?: string; n: number };
  /** The project open in Query, which places can be bookmarked in and
   * documents copied into (ST-13). */
  project?: { id: string; name: string };
  /** Opens a project file in Query, such as a document just copied in. */
  onOpenFile?(ref: FileRef): void;
  /** Told where the browser is whenever that changes: the database and
   * collection shown and the document previewed, or nothing. */
  onLocation?(at: { database: string; path: string; document?: string } | undefined): void;
  /** Manage mode: shows New database, Back up and Compact to those who
   * may (decision `studio-modes`). True when not given. */
  manage?: boolean;
}

export function Browse({ client, perms, onQuery, onContext, onEdit, onTransform, goto, project, onOpenFile, onLocation, manage: manageMode = true }: BrowseProps) {
  const [checking, setChecking] = useState<CheckTarget>();
  const [databases, setDatabases] = useState<string[]>();
  const [treeError, setTreeError] = useState<string>();
  const [children, setChildren] = useState<Map<string, string[]>>(new Map());
  const [open, setOpen] = useState<Set<string>>(new Set());
  const [at, setAt] = useState<Place>();
  const [listing, setListing] = useState<Listing>();
  const [listingError, setListingError] = useState<string>();
  const [doc, setDoc] = useState<ResourceEntry>();
  const [modal, setModal] = useState<Modal>();
  /** A message over the listing; `offer` is a button that acts on it, such
   * as storing the files an import skipped. */
  const [notice, setNotice] = useState<{ kind: "ok" | "error"; text: string; offer?: { label: string; run: () => void } }>();
  const upload = useRef<HTMLInputElement>(null);
  const uploadTo = useRef<Place | undefined>(undefined);
  const folderUpload = useRef<HTMLInputElement | null>(null);
  const [importing, setImporting] = useState<AbortController>();
  const [explorerWidth, setExplorerWidth] = useStoredSize(explorerName("browse"), EXPLORER, "explorer");
  const [previewWidth, setPreviewWidth] = useStoredSize("preview", PREVIEW);
  const contextMenu = useContextMenu();

  const loadDatabases = useCallback(async () => {
    try {
      setDatabases(await client.listDatabases());
      setTreeError(undefined);
    } catch (e) {
      setTreeError(message(e));
    }
  }, [client]);

  /** Lists a place, remembers its sub-collections for the tree, returns it. */
  const list = useCallback(
    async (p: Place) => {
      const l = await client.listCollection(p.database, p.path);
      setChildren((m) => new Map(m).set(key(p), l.collections));
      return l;
    },
    [client],
  );

  useEffect(() => {
    void loadDatabases();
  }, [loadDatabases]);

  // The latest place asked for: an older listing that arrives late, such
  // as after quick Back and Forward presses, is dropped.
  const showing = useRef(0);
  const show = useCallback(
    async (p: Place, preview?: string) => {
      const n = ++showing.current;
      setAt(p);
      setDoc(undefined);
      setListing(undefined);
      setListingError(undefined);
      setNotice(undefined);
      try {
        const l = await list(p);
        if (n !== showing.current) return;
        setListing(l);
        setOpen((o) => new Set(o).add(key(p)));
        if (preview) setDoc(l.resources.find((r) => r.name === preview));
      } catch (e) {
        if (n === showing.current) setListingError(message(e));
      }
    },
    [list],
  );

  const located = useRef(onLocation);
  located.current = onLocation;
  useEffect(() => {
    located.current?.(at && { database: at.database, path: at.path, ...(doc ? { document: doc.name } : {}) });
  }, [at, doc]);

  const went = useRef(0);
  useEffect(() => {
    if (goto && goto.n !== went.current) {
      went.current = goto.n;
      const path = goto.path ?? "";
      // Unfold the tree down to the collection.
      const parts = path ? path.split("/") : [];
      const above = parts.map((_, i) => ({ database: goto.database, path: parts.slice(0, i).join("/") }));
      const n = goto.n;
      void Promise.all(above.map((p) => list(p).catch(() => undefined))).then(() => {
        if (went.current !== n) return;
        setOpen((o) => new Set([...o, ...above.map(key)]));
        void show({ database: goto.database, path }, goto.document);
      });
    }
  }, [goto, show, list]);

  const toggle = async (p: Place) => {
    const k = key(p);
    if (open.has(k)) {
      setOpen((o) => {
        const n = new Set(o);
        n.delete(k);
        return n;
      });
      return;
    }
    setOpen((o) => new Set(o).add(k));
    if (!children.has(k)) {
      try {
        await list(p);
      } catch (e) {
        setChildren((m) => new Map(m).set(k, []));
        setTreeError(message(e));
      }
    }
  };

  const refresh = async (p: Place | undefined = at) => {
    if (!p) return;
    try {
      const l = await list(p);
      if (at && key(at) === key(p)) setListing(l);
    } catch (e) {
      setListingError(message(e));
    }
  };

  const startUpload = (p: Place) => {
    uploadTo.current = p;
    if (!at || key(at) !== key(p)) void show(p);
    upload.current?.click();
  };

  const onUpload = async (files: FileList | null) => {
    const place = uploadTo.current ?? at;
    uploadTo.current = undefined;
    // Copied first: clearing the input empties its live file list.
    const list = files ? Array.from(files) : [];
    if (upload.current) upload.current.value = "";
    if (!list.length || !place || !place.path) return;
    await storeFiles(place, list);
  };

  /** Stores files in a collection, as Upload does, and says how it went. */
  const storeFiles = async (place: Place, files: File[]) => {
    let stored = 0;
    const failed: string[] = [];
    for (const f of files) {
      if (!UPLOADS.test(f.name)) {
        failed.push(`${f.name}: only XML documents, schemas, stylesheets and XQuery or XPath files can be uploaded`);
        continue;
      }
      try {
        // Query files are stored byte for byte, as a project saves them.
        const bytes = new Uint8Array(await f.arrayBuffer());
        if (queryFile(f.name)) await client.storeBinary(place.database, join(place.path, f.name), bytes, { mode: "upsert" });
        else await client.storeDocument(place.database, join(place.path, f.name), bytes, { mode: "upsert" });
        stored++;
      } catch (e) {
        failed.push(`${f.name}: ${message(e)}`);
      }
    }
    await refresh(place);
    setNotice(
      failed.length
        ? { kind: "error", text: `Stored ${stored}; ${failed.length} failed. ${failed.join("; ")}` }
        : { kind: "ok", text: `Stored ${stored} ${stored === 1 ? "document" : "documents"}.` },
    );
  };

  /** Whether a folder can be uploaded into a place: a collection the user
   * may write, as for Upload. */
  const canUploadFolder = (p: Place) => !!p.path && perms.canWrite(p.database, p.path);

  const startFolderUpload = (p: Place) => {
    uploadTo.current = p;
    if (!at || key(at) !== key(p)) void show(p);
    folderUpload.current?.click();
  };

  /**
   * Imports the contents of a folder the user picked into the collection,
   * with a sub-collection for each sub-folder, as `urdr import` does
   * (decision `folder-import`): the folder's own name is not used.
   * It stores what Upload takes, and skips other files; documents that
   * exist are replaced, so
   * uploading the folder again brings the collection up to date.
   */
  const onFolderUpload = async (files: FileList | null) => {
    const place = uploadTo.current ?? at;
    uploadTo.current = undefined;
    const picked = Array.from(files ?? []);
    if (folderUpload.current) folderUpload.current.value = "";
    if (!place || !place.path || picked.length === 0) return;
    // Every path starts with the folder's own name: `letters/1750/a.xml`.
    const root = picked[0]!.webkitRelativePath.split("/")[0] || "folder";
    const entries: ImportEntry[] = picked.map((f) => ({
      path: f.webkitRelativePath.slice(root.length + 1) || f.name,
      size: f.size,
      read: async () => new Uint8Array(await f.arrayBuffer()),
    }));
    await importEntries(place, root, entries);
  };

  /**
   * Imports a folder's files into a collection, as Upload folder does.
   * When it skipped files that `all` would store, such as images and PDFs,
   * the summary offers to store just those too, byte for byte (decision
   * `import-all-files`).
   */
  const importEntries = async (place: Place, root: string, entries: ImportEntry[], all = false) => {
    const stop = new AbortController();
    setImporting(stop);
    setNotice({ kind: "ok", text: `Importing ${root}…` });
    let report: ImportReport | undefined;
    let error: string | undefined;
    try {
      report = await client.importFiles(place.database, place.path, entries, {
        all,
        signal: stop.signal,
        onProgress: (p) => setNotice({ kind: "ok", text: `Importing ${root}: ${p.stored + p.failed} of ${p.total}…` }),
      });
    } catch (e) {
      error = stop.signal.aborted ? `Stopped importing ${root}. The documents stored so far stay.` : message(e);
    } finally {
      setImporting(undefined);
    }
    await refresh(place);
    if (error || !report) {
      setNotice({ kind: "error", text: error ?? "The import did not finish." });
      return;
    }
    const skipped = keepable(report);
    const rest = all ? [] : entries.filter((e) => e.kind !== "folder" && e.kind !== "skip" && skipped.has(e.path));
    setNotice({
      kind: report.failed.length ? "error" : "ok",
      text: importSummary(root, report),
      offer: rest.length
        ? {
            label: `Store the ${rest.length.toLocaleString()} skipped ${rest.length === 1 ? "file" : "files"} too`,
            run: () => void importEntries(place, root, rest, true),
          }
        : undefined,
    });
  };

  /** Whether files are being dragged over the listing, which takes them. */
  const [dropping, setDropping] = useState(false);
  const canDrop = !!at?.path && perms.canWrite(at.database, at.path) && !importing;
  const dragsFiles = (e: DragEvent) => e.dataTransfer.types.includes("Files");
  const dropHandlers = canDrop
    ? {
        onDragEnter: (e: DragEvent<HTMLElement>) => {
          if (!dragsFiles(e)) return;
          e.preventDefault();
          setDropping(true);
        },
        onDragOver: (e: DragEvent<HTMLElement>) => {
          if (!dragsFiles(e)) return;
          e.preventDefault();
          e.dataTransfer.dropEffect = "copy";
        },
        onDragLeave: (e: DragEvent<HTMLElement>) => {
          // Leaving for a row inside the zone is not leaving it.
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDropping(false);
        },
        onDrop: (e: DragEvent<HTMLElement>) => {
          e.preventDefault();
          setDropping(false);
          if (at) void dropped(at, e.dataTransfer);
        },
      }
    : {};

  /** Files dropped on the listing are uploaded; a folder is imported as
   * Upload folder does it: its contents, without its own name. */
  const dropped = async (place: Place, data: DataTransfer) => {
    const items = Array.from(data.items)
      .filter((i) => i.kind === "file")
      .map((i) => i.webkitGetAsEntry?.())
      .filter((e): e is FileSystemEntry => !!e);
    const folders = items.filter((e): e is FileSystemDirectoryEntry => e.isDirectory);
    const files = folders.length ? [] : Array.from(data.files);
    if (!folders.length) {
      if (files.length) await storeFiles(place, files);
      return;
    }
    // One folder alone: its contents, as Upload folder takes them. Several
    // things at once: each folder keeps its name, so their files stay
    // apart, and plain files go at the top.
    const loose = items.filter((e): e is FileSystemFileEntry => e.isFile);
    const alone = folders.length === 1 && !loose.length;
    try {
      const entries: ImportEntry[] = [
        ...(await Promise.all(loose.map((f) => fileEntry(f, f.name)))),
        ...(await Promise.all(folders.map((d) => walkEntry(d, alone ? "" : d.name)))).flat(),
      ];
      await importEntries(place, alone ? folders[0]!.name : `${items.length} dropped items`, entries);
    } catch (e) {
      setNotice({ kind: "error", text: `The dropped folder could not be read: ${message(e)}` });
    }
  };

  /**
   * Exports a database or a collection as plain files, as `urdr export`
   * does (decision `studio-export`): into a folder the user picks, where
   * the browser opens folders, or else as a zip file it downloads. Only
   * what the user may read is exported.
   */
  const exportPlace = async (p: Place) => {
    const what = p.path ? last(p.path) : p.database;
    const name = exportName(p.database, p.path);
    let sink: ExportSink;
    let archive: (() => Blob | undefined) | undefined;
    try {
      if (foldersSupported()) {
        sink = await folderSink(await pickFolder("urdr-export"));
      } else {
        ({ sink, archive } = zipSink(name));
      }
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return;
      setNotice({ kind: "error", text: message(e) });
      return;
    }
    setNotice({ kind: "ok", text: `Exporting ${what}…` });
    try {
      const report = await exportTo(client, p.database, p.path, sink);
      const zip = archive?.();
      if (zip) {
        const url = URL.createObjectURL(zip);
        Object.assign(document.createElement("a"), { href: url, download: `${name}.zip` }).click();
        setTimeout(() => URL.revokeObjectURL(url), 60_000);
      }
      setNotice({ kind: "ok", text: exportSummary(report) });
    } catch (e) {
      setNotice({ kind: "error", text: `The export of ${what} stopped: ${message(e)}${archive ? "" : " What was written stays in the folder, without urdr-export.json."}` });
    }
  };

  const backUp = async (database: string) => {
    setNotice({ kind: "ok", text: `Backing up ${database}…` });
    try {
      const b = await client.backupDatabase(database);
      setNotice({ kind: "ok", text: `Backed up ${database}: ${b.records.toLocaleString()} records, ${formatSize(b.bytes)}. Backups are under Admin.` });
    } catch (e) {
      setNotice({ kind: "error", text: message(e) });
    }
  };

  const collectionQuery = (p: Place) => `for $doc in collection("${uri(p.database, p.path)}")\nreturn base-uri($doc)\n`;

  const bookmark = async (b: Bookmark) => {
    if (!project) return;
    try {
      await addBookmark(project.id, b);
      setNotice({ kind: "ok", text: `Added to ${project.name}.` });
    } catch (e) {
      setNotice({ kind: "error", text: message(e) });
    }
  };

  /** Copies a stored document into the open project as a file linked to
   * it, so Save to database writes it back (ST-D16), and opens it. */
  const copyIn = async (ref: DocumentRef) => {
    if (!project) return;
    try {
      const { data, version } = await client.retrieve(ref.database, ref.path);
      const text = new TextDecoder().decode(data);
      const whole = await getProject(project.id);
      if (!whole) throw new Error(`${project.name} is gone.`);
      const taken = new Set((await listEntries(whole)).files.map((f) => f.path));
      const name = last(ref.path);
      const dot = name.lastIndexOf(".");
      let path = name;
      for (let n = 2; taken.has(path); n++) path = dot > 0 ? `${name.slice(0, dot)} (${n})${name.slice(dot)}` : `${name} (${n})`;
      const file = { project: project.id, path };
      await createFile(file, text);
      await setLink(file, { database: ref.database, path: ref.path, version });
      onOpenFile?.(file);
    } catch (e) {
      setNotice({ kind: "error", text: message(e) });
    }
  };

  /** The menu of a database (empty path) or collection: its right-click
   * menu, and with `bar` its head bar's ⋯, which leaves out what the bar
   * shows as buttons. */
  const placeItems = (p: Place, bar = false): (MenuEntry | false)[] => {
    const canWrite = p.path ? perms.canWrite(p.database, p.path) : perms.canManage(p.database);
    const manage = perms.canManage(p.database);
    // Backing up and compacting are Manage's; dropping stays in both.
    const administer = manageMode && manage;
    return [
      !bar && { label: "Open", onSelect: () => void show(p) },
      !bar && { label: `Query this ${p.path ? "collection" : "database"}`, onSelect: () => onQuery(collectionQuery(p), null) },
      { label: "Check against schema…", onSelect: () => setChecking({ ...p, document: false }) },
      { label: foldersSupported() ? "Export to folder…" : "Export as zip", onSelect: () => void exportPlace(p) },
      "-",
      !bar && canWrite && { label: "New collection…", onSelect: () => setModal({ kind: "new-collection", place: p }) },
      !!p.path && perms.canWrite(p.database, p.path) && { label: "New document…", onSelect: () => setModal({ kind: "new-document", place: p }) },
      !bar && !!p.path && perms.canWrite(p.database, p.path) && { label: "Upload…", onSelect: () => startUpload(p) },
      canUploadFolder(p) && { label: "Upload folder…", onSelect: () => startFolderUpload(p) },
      // Before a big import: here, where documents go in, so Edit has it
      // too (decision `studio-modes`); Settings › Indexes shows the state.
      !!p.path && perms.canWrite(p.database, p.path) && { label: "Defer value index for an import…", onSelect: () => setModal({ kind: "defer", place: p }) },
      !p.path && administer && { label: "Back up", onSelect: () => void show(p).then(() => backUp(p.database)) },
      !p.path && administer && { label: "Compact…", onSelect: () => setModal({ kind: "compact", database: p.database }) },
      "-",
      !!project && { label: `Add to ${project.name}`, onSelect: () => void bookmark(placeBookmark(p)) },
      { label: project ? "Add to another project…" : "Add to project…", onSelect: () => setModal({ kind: "add-to-project", place: placeBookmark(p) }) },
      { label: "Copy path", hint: uri(p.database, p.path), onSelect: () => void navigator.clipboard?.writeText(uri(p.database, p.path)) },
      { label: <>Copy as <span className="mono">collection()</span></>, onSelect: () => void navigator.clipboard?.writeText(`collection("${uri(p.database, p.path)}")`) },
      { label: "Copy query", hint: "for $doc in collection(…)", onSelect: () => void navigator.clipboard?.writeText(collectionQuery(p)) },
      manage && { label: p.path ? "Drop collection…" : "Drop database…", onSelect: () => setModal({ kind: "drop", place: p }) },
    ];
  };
  const placeMenu = (e: MouseEvent, p: Place) => contextMenu.open(e, p.path ? last(p.path) : p.database, placeItems(p));

  /** The menu of a document in the listing: its right-click menu, and
   * with `bar` the preview's ⋯, which leaves out what the preview's bar
   * shows as buttons. */
  const documentItems = (p: Place, r: ResourceEntry, bar = false): (MenuEntry | false | undefined)[] => {
    const ref: DocumentRef = { database: p.database, path: join(p.path, r.name) };
    const xml = r.kind === "xml";
    const xsl = xml && /\.xslt?$/i.test(r.name);
    return [
      !bar && xml && { label: "Query this document", onSelect: () => onQuery("/*\n", ref) },
      xml && { label: "Use as query context", onSelect: () => onContext(ref) },
      xml && {
        label: (
          <>
            Bind to <span className="mono">$doc</span> in a new query
          </>
        ),
        onSelect: () => onQuery(`let $doc := doc("${uri(ref.database, ref.path)}")\nreturn $doc/*\n`, null),
      },
      !bar && xml && {
        // A stylesheet opens in a tab that can also run it.
        label: xsl ? "Open as stylesheet" : "Edit as XML",
        disabled: r.size > EDIT_LIMIT,
        hint: r.size > EDIT_LIMIT ? "Too large" : undefined,
        onSelect: () => onEdit(ref),
      },
      !bar && !xml && queryFile(r.name) && {
        label: "Open in editor",
        disabled: r.size > EDIT_LIMIT,
        hint: r.size > EDIT_LIMIT ? "Too large" : undefined,
        onSelect: () => onEdit({ ...ref, binary: true }),
      },
      xml && !xsl && { label: "Transform with XSLT", onSelect: () => onTransform(ref) },
      xml && { label: "Check against schema…", onSelect: () => setChecking({ ...ref, document: true }) },
      "-",
      project && xml && { label: `Add to ${project.name}`, onSelect: () => void bookmark({ kind: "document", database: ref.database, path: ref.path }) },
      xml && { label: project ? "Add to another project…" : "Add to project…", onSelect: () => setModal({ kind: "add-to-project", place: { kind: "document", database: ref.database, path: ref.path } }) },
      project && (xml || queryFile(r.name)) && r.size <= EDIT_LIMIT && { label: `Copy into ${project.name}`, onSelect: () => void copyIn(ref) },
      { label: "Copy path", hint: uri(ref.database, ref.path), onSelect: () => void navigator.clipboard?.writeText(uri(ref.database, ref.path)) },
      xml && { label: <>Copy as <span className="mono">doc()</span></>, onSelect: () => void navigator.clipboard?.writeText(`doc("${uri(ref.database, ref.path)}")`) },
      // A file the editor cannot open has Download on the bar instead.
      !(bar && !xml && !queryFile(r.name)) && { label: "Download", onSelect: () => void downloadDocument(client, ref, r) },
      perms.canWrite(p.database, p.path) && { label: "Delete…", onSelect: () => setModal({ kind: "delete", ref }) },
    ];
  };
  const documentMenu = (e: MouseEvent, p: Place, r: ResourceEntry) => contextMenu.open(e, r.name, documentItems(p, r));

  const tree = (p: Place, depth: number) => {
    const k = key(p);
    const isOpen = open.has(k);
    const selected = at && key(at) === k;
    const kids = children.get(k);
    return (
      <div key={k} role="treeitem" aria-expanded={isOpen} aria-selected={!!selected}>
        <button
          type="button"
          className="row"
          aria-current={selected ? "true" : undefined}
          style={{ paddingLeft: 8 + depth * 14 }}
          onClick={() => void show(p)}
          onContextMenu={(e) => placeMenu(e, p)}
        >
          <span
            className="chev"
            aria-label={isOpen ? "Collapse" : "Expand"}
            onClick={(e) => {
              e.stopPropagation();
              void toggle(p);
            }}
          >
            <Icon name={isOpen ? "chevd" : "chev"} size={12} />
          </span>
          <Icon name={p.path ? "folder" : "db"} size={15} />
          <span className="name">{p.path ? last(p.path) : p.database}</span>
        </button>
        {isOpen && kids && kids.length > 0 && (
          <div role="group">{kids.map((c) => tree({ database: p.database, path: c }, depth + 1))}</div>
        )}
      </div>
    );
  };

  const crumbs = at ? [at.database, ...(at.path ? at.path.split("/") : [])] : [];
  const resources = listing?.resources ?? [];
  const total = resources.reduce((n, r) => n + r.size, 0);

  return (
    <>
      <aside className="panel explorer" aria-label="Databases" style={{ flexBasis: explorerWidth }}>
        <PanelHead label="Databases">
          <HeadButton label="Refresh databases" icon="refresh" title="Refresh" onClick={() => void loadDatabases()} />
          {manageMode && perms.canCreateDatabase() && <HeadButton label="New database" icon="db" badge="plus" onClick={() => setModal({ kind: "new-database" })} />}
        </PanelHead>
        {treeError && <div className="empty error">{treeError}</div>}
        {databases && databases.length === 0 && <div className="empty">No databases you may read.</div>}
        <div role="tree" aria-label="Databases" style={{ display: "flex", flexDirection: "column", gap: 1 }}>
          {databases?.map((d) => tree({ database: d, path: "" }, 0))}
        </div>
      </aside>
      <Splitter axis="x" label="Resize the databases" value={explorerWidth} size={EXPLORER} onChange={setExplorerWidth} />
      <input
        ref={upload}
        type="file"
        accept={`${UPLOAD_EXTENSIONS.map((e) => `.${e}`).join(",")},application/xml,text/xml`}
        multiple
        hidden
        aria-label="Upload documents"
        onChange={(e) => void onUpload(e.target.files)}
      />
      <input
        ref={(el) => {
          // React has no prop for it: the picker chooses a folder, and
          // each file carries its path inside it.
          el?.setAttribute("webkitdirectory", "");
          folderUpload.current = el;
        }}
        type="file"
        hidden
        aria-label="Upload a folder"
        onChange={(e) => void onFolderUpload(e.target.files)}
      />
      <main className="browse">
        <section className="panel listing" aria-label="Collection">
          {!at ? (
            <div className="placeholder">Pick a database or collection.</div>
          ) : (
            <>
              {/* The editor's toolbar (docs/studio/design.md, Browse): where
                  we are on the left, then ⋯, the secondary buttons and the
                  one primary on the right, all text. */}
              <div className="pickers listing-bar">
                <nav className="quiet located crumbs" aria-label="Path">
                  {crumbs.map((c, i) => {
                    const p = { database: at.database, path: crumbs.slice(1, i + 1).join("/") };
                    return (
                      <span key={i} style={{ display: "contents" }}>
                        {i > 0 && <span>/</span>}
                        {i === crumbs.length - 1 ? (
                          <span className="here">{c}</span>
                        ) : (
                          <button type="button" className="crumb" onClick={() => void show(p)}>
                            {c}
                          </button>
                        )}
                      </span>
                    );
                  })}
                </nav>
                {listing && (
                  <span className="meta">
                    {resources.length} {resources.length === 1 ? "document" : "documents"} · {listing.collections.length}{" "}
                    {listing.collections.length === 1 ? "sub-collection" : "sub-collections"}
                    {resources.length > 0 && ` · ${formatSize(total)}`}
                  </span>
                )}
                <span className="tools">
                  <MoreButton items={() => placeItems(at, true)} />
                  <button type="button" className="btn" onClick={() => onQuery(collectionQuery(at), null)}>
                    Query
                  </button>
                  {(at.path ? perms.canWrite(at.database, at.path) : perms.canManage(at.database)) && (
                    // A database holds collections only: making one is its main verb.
                    <button type="button" className={at.path ? "btn" : "btn primary"} onClick={() => setModal({ kind: "new-collection", place: at })}>
                      New collection
                    </button>
                  )}
                  {at.path && perms.canWrite(at.database, at.path) && (
                    <button type="button" className="btn primary" onClick={() => startUpload(at)}>
                      Upload
                    </button>
                  )}
                </span>
              </div>
              {notice && (
                <div className={`notice ${notice.kind} inline`} role={notice.kind === "error" ? "alert" : "status"}>
                  {notice.text}
                  {notice.offer && !importing && (
                    <button type="button" className="btn" style={{ marginLeft: 8 }} onClick={notice.offer.run}>
                      {notice.offer.label}
                    </button>
                  )}
                  {importing && (
                    <button type="button" className="btn" style={{ marginLeft: 8 }} onClick={() => importing.abort()}>
                      Stop
                    </button>
                  )}
                </div>
              )}
              {listingError && (
                <div className="notice error inline" role="alert">
                  {listingError}
                </div>
              )}
              {listing && (
                // The drop area holds the scrolling table, so the hint over it
                // stays put and inside the panel's rounded edge.
                <div className="drop-area" {...dropHandlers}>
                  {dropping && (
                    <div className="drop-hint" aria-hidden="true">
                      <Icon name="upload" size={18} />
                      Drop to upload into {at.path}
                    </div>
                  )}
                  <div className="table-wrap">
                    <table className="table">
                      <thead>
                        <tr>
                          <th>Name</th>
                          <th>Kind</th>
                          <th className="num">Size</th>
                          <th>Changed</th>
                        </tr>
                      </thead>
                      <tbody>
                        {listing.collections.map((c) => (
                          <tr
                            key={c}
                            className="clickable"
                            onClick={() => void show({ database: at.database, path: c })}
                            onContextMenu={(e) => placeMenu(e, { database: at.database, path: c })}
                          >
                            <td>
                              <button type="button" className="cell-name">
                                <Icon name="folder" size={15} />
                                <span>{last(c)}</span>
                              </button>
                            </td>
                            <td>Collection</td>
                            <td className="num">—</td>
                            <td>—</td>
                          </tr>
                        ))}
                        {resources.map((r) => (
                          <tr
                            key={r.name}
                            className="clickable"
                            aria-selected={doc?.name === r.name}
                            onClick={() => setDoc(r)}
                            // A double-click opens what the editor can open; a
                            // file it cannot stays in the preview.
                            onDoubleClick={() => {
                              if (!editable(r)) return;
                              const ref = { database: at.database, path: join(at.path, r.name) };
                              onEdit(r.kind === "xml" ? ref : { ...ref, binary: true });
                            }}
                            onContextMenu={(e) => {
                              setDoc(r);
                              documentMenu(e, at, r);
                            }}
                          >
                            <td>
                              <button type="button" className="cell-name">
                                <Icon name={r.kind === "xml" ? "xml" : queryFile(r.name) ? "query" : "file"} size={15} />
                                <span>{r.name}</span>
                              </button>
                            </td>
                            <td>{r.kind === "xml" ? "XML" : queryFile(r.name) ? (fileKind(r.name) === "xpath" ? "XPath" : "XQuery") : "Binary"}</td>
                            <td className="num">{formatSize(r.size)}</td>
                            <td>{formatDate(r.changed)}</td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                    {listing.collections.length === 0 && resources.length === 0 && (
                      <div className="placeholder">{at.path ? "This collection is empty." : "This database has no collections yet."}</div>
                    )}
                  </div>
                </div>
              )}
            </>
          )}
        </section>
        {at && doc && (
          <Splitter axis="x" after label="Resize the preview" value={previewWidth} size={PREVIEW} onChange={setPreviewWidth} />
        )}
        {at && doc && (
          <Preview
            width={previewWidth}
            key={`${key(at)}/${doc.name}`}
            client={client}
            place={at}
            entry={doc}
            more={() => documentItems(at, doc, true)}
            onQuery={onQuery}
            onEdit={onEdit}
          />
        )}
      </main>
      {contextMenu.menu}
      {checking && (
        <SchemaCheck
          client={client}
          target={checking}
          onClose={() => setChecking(undefined)}
          onOpen={(ref) => {
            setChecking(undefined);
            onEdit(ref);
          }}
        />
      )}
      {modal?.kind === "new-database" && (
        <NameDialog
          title="New database"
          label="Name"
          action="Create"
          onClose={() => setModal(undefined)}
          onSubmit={async (name) => {
            await client.createDatabase(name);
            await loadDatabases();
            await show({ database: name, path: "" });
          }}
        />
      )}
      {modal?.kind === "new-collection" && (
        <NameDialog
          title="New collection"
          label="Name"
          action="Create"
          prefix={`${uri(modal.place.database, modal.place.path)}/`}
          onClose={() => setModal(undefined)}
          onSubmit={async (name) => {
            const p = modal.place;
            await client.createCollection(p.database, join(p.path, name));
            if (at && key(at) === key(p)) await refresh();
            else await list(p).catch(() => undefined);
          }}
        />
      )}
      {modal?.kind === "new-document" && (
        <NewDocumentDialog
          client={client}
          place={modal.place}
          onClose={() => setModal(undefined)}
          onCreated={async (ref) => {
            const p = modal.place;
            if (at && key(at) === key(p)) await refresh();
            else await list(p).catch(() => undefined);
            onEdit(ref);
          }}
        />
      )}
      {modal?.kind === "add-to-project" && (
        <AddToProjectDialog
          place={modal.place}
          open={project?.id}
          onClose={() => setModal(undefined)}
          onAdded={(p) => setNotice({ kind: "ok", text: `Added to ${p.name}.` })}
        />
      )}
      {modal?.kind === "compact" && (
        <ConfirmDialog
          title="Compact database"
          action="Compact"
          danger={false}
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            const d = modal.database;
            const r = await client.compactDatabase(d);
            setNotice({
              kind: "ok",
              text: `Compacted ${d}: ${formatSize(Number(r.bytesBefore))} → ${formatSize(Number(r.bytesAfter))}.`,
            });
          }}
        >
          Compact <b>{modal.database}</b>? It is copied, packed, into fresh files, which needs free disk space while it runs. Writes to it wait until it finishes.
        </ConfirmDialog>
      )}
      {modal?.kind === "defer" && (
        <ConfirmDialog
          title="Defer the value index"
          action="Defer"
          danger={false}
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            const { database, path } = modal.place;
            await client.deferValueIndex(database, path);
            setNotice({ kind: "ok", text: `Deferred the value index of ${path} until it is built again.` });
          }}
        >
          Turn off the value index of <b>{modal.place.path}</b> for a big import? Documents stored next go in several times faster. Queries give the same
          answers, more slowly, until the index is built: by a manager of the database, or by the server once the database has been idle for five minutes.
        </ConfirmDialog>
      )}
      {modal?.kind === "drop" && (
        <ConfirmDialog
          title={modal.place.path ? "Drop collection" : "Drop database"}
          action="Drop"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            const p = modal.place;
            if (p.path) {
              await client.dropCollection(p.database, p.path);
              await show(parentOf(p));
            } else {
              await client.dropDatabase(p.database);
              if (at?.database === p.database) {
                setAt(undefined);
                setListing(undefined);
              }
              await loadDatabases();
            }
          }}
        >
          <span className="mono">
            {[modal.place.database, modal.place.path].filter(Boolean).join("/")}
          </span>{" "}
          and everything in it will be deleted. This cannot be undone.
        </ConfirmDialog>
      )}
      {modal?.kind === "delete" && (
        <ConfirmDialog
          title="Delete document"
          action="Delete"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await client.deleteDocument(modal.ref.database, modal.ref.path);
            setDoc(undefined);
            await refresh();
          }}
        >
          <span className="mono">
            {modal.ref.database}/{modal.ref.path}
          </span>{" "}
          will be deleted. This cannot be undone.
        </ConfirmDialog>
      )}
    </>
  );
}

function Preview({
  width,
  client,
  place,
  entry,
  more,
  onQuery,
  onEdit,
}: {
  width: number;
  client: Client;
  place: Place;
  entry: ResourceEntry;
  /** The ⋯ menu's items: the document's right-click menu less the bar's buttons. */
  more: () => (MenuEntry | false | undefined)[];
  onQuery: BrowseProps["onQuery"];
  onEdit: BrowseProps["onEdit"];
}) {
  const ref: DocumentRef = { database: place.database, path: join(place.path, entry.name) };
  const [text, setText] = useState<string>();
  const [error, setError] = useState<string>();
  const query = entry.kind !== "xml" && queryFile(entry.name);
  const xsl = entry.kind === "xml" && /\.xslt?$/i.test(entry.name);
  useEffect(() => {
    if (entry.kind !== "xml" && !query) return;
    let live = true;
    (query ? client.retrieve(ref.database, ref.path).then((r) => r.data) : client.retrieveDocument(ref.database, ref.path)).then(
      (bytes) => live && setText(new TextDecoder().decode(bytes.subarray(0, PREVIEW_BYTES))),
      (e) => live && setError(message(e)),
    );
    return () => {
      live = false;
    };
    // The key on <Preview> remounts it for another document.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  // The coloured source is made once per text. Up to PREVIEW_BYTES of it is
  // tens of thousands of spans: parsing and comparing them again on each
  // render, as on every move while the splitter is dragged, made resizing
  // the preview lag. The blocks let the browser lay out only those in sight.
  const source = useMemo(
    () =>
      text === undefined ? undefined : (
        <pre className="source" aria-label="Source">
          {highlightedBlocks(text, query ? "xquery" : "xml")}
        </pre>
      ),
    [text, query],
  );

  return (
    <section className="panel preview" aria-label="Preview" style={{ flex: `0 1 ${width}px` }}>
      {/* The editor's toolbar: the name, then ⋯, Query and the main
          verb, Edit (Open for a stylesheet or query), or Download for a
          file the editor cannot open. */}
      <div className="pickers preview-bar">
        <span className="quiet located" title={`/${ref.database}/${ref.path}`}>
          <span className="value mono">{entry.name}</span>
        </span>
        <span className="tools">
          <MoreButton items={more} />
          {entry.kind === "xml" && (
            <button type="button" className="btn" onClick={() => onQuery("/*\n", ref)}>
              Query
            </button>
          )}
          {entry.kind === "xml" || query ? (
            <button
              type="button"
              className="btn primary"
              disabled={entry.size > EDIT_LIMIT}
              title={entry.size > EDIT_LIMIT ? "Too large to open in the editor" : xsl ? "Open as stylesheet" : query ? "Open in editor" : "Edit as XML"}
              onClick={() => onEdit(query ? { ...ref, binary: true } : ref)}
            >
              {xsl || query ? "Open" : "Edit"}
            </button>
          ) : (
            <button type="button" className="btn primary" onClick={() => void downloadDocument(client, ref, entry)}>
              Download
            </button>
          )}
        </span>
      </div>
      <dl className="facts">
        <dt>Path</dt>
        <dd className="mono">
          /{ref.database}/{ref.path}
        </dd>
        <dt>Size</dt>
        <dd>{formatSize(entry.size)}</dd>
        <dt>Created</dt>
        <dd>{formatDate(entry.created)}</dd>
        <dt>Changed</dt>
        <dd>{formatDate(entry.changed)}</dd>
      </dl>
      <div className="preview-body">
        {entry.kind !== "xml" && !query ? (
          <div className="placeholder">A binary resource has no preview. Download it to open it.</div>
        ) : error ? (
          <div className="notice error inline" role="alert">
            {error}
          </div>
        ) : text === undefined ? (
          <div className="placeholder">Loading…</div>
        ) : (
          <>
            {source}
            {entry.size > PREVIEW_BYTES && <div className="placeholder">Showing the first {formatSize(PREVIEW_BYTES)}. Download it to see all of it.</div>}
          </>
        )}
      </div>
    </section>
  );
}

/** A dropped file as an import entry at `path`. */
function fileEntry(entry: FileSystemFileEntry, path: string): Promise<ImportEntry> {
  return new Promise((resolve, reject) =>
    entry.file((f) => resolve({ path, size: f.size, read: async () => new Uint8Array(await f.arrayBuffer()) }), reject),
  );
}

/** Every file under a dropped folder, with paths inside it. */
async function walkEntry(dir: FileSystemDirectoryEntry, prefix: string): Promise<ImportEntry[]> {
  const reader = dir.createReader();
  const children: FileSystemEntry[] = [];
  // A reader hands out a folder's entries in batches until one is empty.
  for (;;) {
    const batch = await new Promise<FileSystemEntry[]>((resolve, reject) => reader.readEntries(resolve, reject));
    if (!batch.length) break;
    children.push(...batch);
  }
  const out: ImportEntry[] = [];
  for (const c of children) {
    const path = prefix ? `${prefix}/${c.name}` : c.name;
    if (c.isDirectory) out.push(...(await walkEntry(c as FileSystemDirectoryEntry, path)));
    else if (c.isFile) out.push(await fileEntry(c as FileSystemFileEntry, path));
  }
  return out;
}
