// Publishing a project folder to a collection (work package MOD-03,
// decision `module-imports`). A folder mapped to a collection
// (projects.PublishTarget) is compared with what its last publish left in
// the database: files never published there are new and stored only if
// nothing is at their path yet; files changed since are stored only if
// the stored copy is still the version that publish left. Anything else
// is a conflict, which is listed and left alone unless the user chooses
// to replace it. The server checks the user's write privilege as for
// every store; nothing here is new to the protocol.
import { importKind, UrdrError, type Client } from "@urdr/client";
import { join, listFiles, parentOf, recordPublished, relative, within, type PublishedFile, type PublishTarget } from "./projects";

/** Why a file is not published as it is. */
export type ConflictReason =
  /** Something is at its path that no publish from here put there. */
  | "exists"
  /** The stored copy changed since this project last published it. */
  | "changed"
  /** The stored copy was deleted since this project last published it. */
  | "deleted";

/** One file of the folder and what publishing does with it. */
export interface PlannedFile {
  /** Its path in the project. */
  path: string;
  /** Its path inside the published folder, which is its record's key. */
  rel: string;
  /** Its path in the database. */
  target: string;
  text: string;
  hash: string;
  /** Stored as a binary resource (queries), or as an XML document. */
  binary: boolean;
  state: "new" | "changed" | "unchanged" | "conflict";
  why?: ConflictReason;
  /** The version its last publish left, which a store is checked against. */
  expected?: string;
}

export interface Plan {
  target: PublishTarget;
  /** The folder's files that are published, in path order. */
  files: PlannedFile[];
  /** Files in the folder that are not stored: not XML, a schema, a
   * stylesheet or a query. */
  leftOut: string[];
  /** Collections that do not exist yet, parents first. */
  missing: string[];
}

/** A short, stable hash of a file's text, to tell whether it changed. */
export function hashText(text: string): string {
  // cyrb53: fast and well spread; this is no security check, only a
  // way to see that a file is still what was published.
  let h1 = 0xdeadbeef;
  let h2 = 0x41c6ce57;
  for (let i = 0; i < text.length; i++) {
    const ch = text.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 2654435761);
    h2 = Math.imul(h2 ^ ch, 1597334677);
  }
  h1 = Math.imul(h1 ^ (h1 >>> 16), 2246822507) ^ Math.imul(h2 ^ (h2 >>> 13), 3266489909);
  h2 = Math.imul(h2 ^ (h2 >>> 16), 2246822507) ^ Math.imul(h1 ^ (h1 >>> 13), 3266489909);
  return `${text.length.toString(36)}-${(h2 >>> 0).toString(36)}${(h1 >>> 0).toString(36)}`;
}

/** Where a project path goes in the database. */
export function targetPath(target: Pick<PublishTarget, "folder" | "collection">, path: string): string {
  return join(target.collection, relative(target.folder, path));
}

/** What publishing `target` of `project` would do now: reads the folder's
 * files and the versions in the database, and stores nothing. */
export async function planPublish(client: Client, project: string, target: PublishTarget): Promise<Plan> {
  const all = (await listFiles(project)).filter((f) => !target.folder || within(f.path, target.folder));
  const leftOut: string[] = [];
  const kept = all.filter((f) => {
    if (importKind(f.path) !== "skip") return true;
    leftOut.push(f.path);
    return false;
  });

  // The versions in the database, read one collection at a time.
  const versions = new Map<string, string>();
  const missing = new Set<string>();
  const collections = new Set<string>();
  for (const f of kept) for (let c = parentOf(targetPath(target, f.path)); ; c = parentOf(c)) {
    collections.add(c);
    if (!c) break;
  }
  const exists = new Map<string, boolean>();
  for (const c of [...collections].sort((a, b) => a.length - b.length)) {
    // Below a missing collection, nothing exists.
    if (c && exists.get(parentOf(c)) === false) {
      exists.set(c, false);
      continue;
    }
    try {
      const listing = await client.listCollection(target.database, c);
      exists.set(c, true);
      for (const r of listing.resources) versions.set(join(c, r.name), r.version);
    } catch (e) {
      if (!(e instanceof UrdrError && e.code === "urdr:RES0001") || !c) throw e;
      exists.set(c, false);
    }
  }
  for (const [c, there] of exists) if (!there) missing.add(c);

  const files: PlannedFile[] = kept.map((f) => {
    const rel = relative(target.folder, f.path);
    const path = targetPath(target, f.path);
    const hash = hashText(f.text);
    const record = target.published[rel];
    const stored = versions.get(path);
    const base = { path: f.path, rel, target: path, text: f.text, hash, binary: importKind(f.path) === "binary" };
    if (!record) return stored === undefined ? { ...base, state: "new" } : { ...base, state: "conflict", why: "exists" };
    if (stored === undefined) return { ...base, state: "conflict", why: "deleted", expected: record.version };
    if (stored !== record.version) return { ...base, state: "conflict", why: "changed", expected: record.version };
    return { ...base, state: record.hash === hash ? "unchanged" : "changed", expected: record.version };
  });
  return { target, files, leftOut, missing: [...missing].sort((a, b) => a.length - b.length || a.localeCompare(b)) };
}

/** What a publish did. */
export interface Published {
  stored: PlannedFile[];
  /** Files not stored because the database changed under them. */
  conflicts: PlannedFile[];
  /** Files the server refused for another reason, with its message. */
  failed: { file: PlannedFile; error: string }[];
}

/**
 * Publishes a plan: creates the missing collections, then stores its new
 * and changed files, each checked against the database as planned. With
 * `replace`, its conflicts are stored too, replacing what is there. What
 * was stored is recorded in the project as it goes, so a publish that
 * stops halfway is picked up by the next one.
 */
export async function publish(client: Client, project: string, plan: Plan, options: { replace?: boolean } = {}): Promise<Published> {
  const { target } = plan;
  const out: Published = { stored: [], conflicts: [], failed: [] };
  const records: Record<string, PublishedFile | undefined> = {};
  // Records of files no longer in the folder are dropped.
  const here = new Set(plan.files.map((f) => f.rel));
  for (const rel of Object.keys(target.published)) if (!here.has(rel)) records[rel] = undefined;
  try {
    for (const c of plan.missing) {
      try {
        await client.createCollection(target.database, c);
      } catch (e) {
        if (!(e instanceof UrdrError && e.code === "urdr:RES0002")) throw e;
      }
    }
    for (const f of plan.files) {
      if (f.state === "unchanged" || (f.state === "conflict" && !options.replace)) continue;
      const check =
        f.state === "conflict"
          ? { mode: "upsert" as const }
          : f.state === "new"
            ? { mode: "create" as const }
            : { expectedVersion: f.expected! };
      try {
        const version = f.binary
          ? await client.storeBinary(target.database, f.target, f.text, check)
          : await client.storeDocument(target.database, f.target, f.text, check);
        records[f.rel] = { version, hash: f.hash };
        out.stored.push(f);
      } catch (e) {
        if (e instanceof UrdrError && (e.isVersionConflict || e.code === "urdr:RES0002")) {
          out.conflicts.push({ ...f, state: "conflict", why: e.isVersionConflict ? (f.why ?? "changed") : "exists" });
        } else {
          out.failed.push({ file: f, error: e instanceof Error ? e.message : String(e) });
        }
      }
    }
  } finally {
    if (Object.keys(records).length) await recordPublished(project, target.folder, records);
  }
  return out;
}
