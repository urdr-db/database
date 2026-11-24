// What a user may do, worked out from grants for people to read
// (spec/protocol §4b). `manage` includes `write`, which includes `read`; a
// grant on a collection covers everything under it. Each line keeps where
// it comes from (the user's own grant, or a role), when Studio knows.
import type { Grant } from "@urdr/client";

/** 0 none, 1 read, 2 write, 3 manage. */
export type Level = 0 | 1 | 2 | 3;

export const LEVEL_NAME = ["None", "Read", "Write", "Manage"] as const;

const RANK: Record<string, Level> = { read: 1, write: 2, manage: 3 };

export const SERVER_PRIVILEGES = ["create-database", "manage-users", "files", "network", "processes"] as const;
export type ServerPrivilege = (typeof SERVER_PRIVILEGES)[number];

/** What each server privilege lets its holder do, in plain words. */
export const SERVER_PRIVILEGE_TEXT: Record<ServerPrivilege, { title: string; detail: string }> = {
  "create-database": { title: "Create databases", detail: "and manage each one they create" },
  "manage-users": { title: "Manage users and roles", detail: "create, drop, set passwords, grant and revoke" },
  files: { title: "Files in queries", detail: "read and write the folders the server opens to queries" },
  network: { title: "Network in queries", detail: "reach the hosts the server opens to queries" },
  processes: { title: "Programs in queries", detail: "run the programs the server opens to queries" },
};

/** A grant and where it came from: a role's name, or `undefined` for the user's own. */
export interface Sourced {
  grant: Grant;
  role?: string;
}

export interface Reach {
  level: Level;
  /** Each role that gives this level, and `""` for the user's own grant. */
  from: string[];
}

export interface DatabaseAccess extends Reach {
  database: string;
  /** Collections where the user may do more than on the whole database. */
  collections: (Reach & { path: string })[];
}

export interface Access {
  /** Each server privilege held, with where it comes from. */
  server: Map<ServerPrivilege, string[]>;
  /** Databases the user may reach, by name. */
  databases: DatabaseAccess[];
}

const add = (r: Reach, level: Level, from: string) => {
  if (level > r.level) {
    r.level = level;
    r.from = [from];
  } else if (level === r.level && !r.from.includes(from)) {
    r.from.push(from);
  }
};

export function accessFrom(items: Sourced[]): Access {
  const server = new Map<ServerPrivilege, string[]>();
  const dbs = new Map<string, { whole: Reach; colls: Map<string, Reach> }>();
  for (const { grant, role } of items) {
    const from = role ?? "";
    if (!("database" in grant)) {
      const list = server.get(grant.privilege) ?? [];
      if (!list.includes(from)) list.push(from);
      server.set(grant.privilege, list);
      continue;
    }
    const level = RANK[grant.privilege] ?? 0;
    let db = dbs.get(grant.database);
    if (!db) dbs.set(grant.database, (db = { whole: { level: 0, from: [] }, colls: new Map() }));
    const path = grant.collection?.replace(/^\/+|\/+$/g, "") ?? "";
    if (!path) {
      add(db.whole, level, from);
    } else {
      let c = db.colls.get(path);
      if (!c) db.colls.set(path, (c = { level: 0, from: [] }));
      add(c, level, from);
    }
  }
  const databases = [...dbs.entries()]
    .map(([database, { whole, colls }]) => ({
      database,
      ...whole,
      collections: [...colls.entries()]
        .map(([path, r]) => ({ path, ...r }))
        // A collection grant that the whole database already covers says nothing new.
        .filter((c) => c.level > whole.level)
        .sort((a, b) => a.path.localeCompare(b.path)),
    }))
    .sort((a, b) => a.database.localeCompare(b.database));
  return { server, databases };
}

/** "your own grant", "role editors", "roles editors and readers". */
export function sourceText(from: string[], own = "own grant"): string {
  const roles = from.filter((f) => f);
  const parts: string[] = [];
  if (from.includes("")) parts.push(own);
  if (roles.length === 1) parts.push(`role ${roles[0]}`);
  if (roles.length > 1) parts.push(`roles ${roles.slice(0, -1).join(", ")} and ${roles[roles.length - 1]}`);
  return parts.join(" and ");
}
