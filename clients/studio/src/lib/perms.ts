// What the logged-in user may do, from their roles and grants
// (spec/protocol §4b): `manage` includes `write`, which includes `read`;
// a grant on a collection covers everything under it; the built-in `admin`
// role may do everything. Studio hides actions the user may not take.
import type { Client, Grant } from "@urdr/client";

export interface Permissions {
  /** False while Studio cannot tell; then every action shows. */
  known: boolean;
  /** The user's roles, as the server names them. */
  roles: string[];
  canCreateDatabase(): boolean;
  /** Users, roles and grants, and restoring and deleting backups. */
  canManageUsers(): boolean;
  /** Has the built-in `admin` role: may do everything, and read the
   * server's log. */
  isAdmin(): boolean;
  /** `manage` on the database, or with `path` on that collection. */
  canManage(database: string, path?: string): boolean;
  canWrite(database: string, path: string): boolean;
  /** Has anything to administer: the `admin` role, `manage-users`,
   * `create-database`, or `manage` on a database or collection. Studio's
   * Manage mode is offered only then (decision `studio-modes`). */
  managesAnything(): boolean;
}

const RANK = { read: 1, write: 2, manage: 3 } as const;

function covers(grant: Grant, level: 1 | 2 | 3, database: string, path: string): boolean {
  const rank = RANK[grant.privilege as keyof typeof RANK];
  if (!rank || rank < level || !("database" in grant) || grant.database !== database) return false;
  const on = "collection" in grant && grant.collection ? grant.collection : "";
  return on === "" || path === on || path.startsWith(on + "/");
}

export function permissionsFrom(roles: string[], grants: Grant[]): Permissions {
  const admin = roles.includes("admin");
  const has = (level: 1 | 2 | 3, database: string, path: string) =>
    admin || grants.some((g) => covers(g, level, database, path));
  return {
    known: true,
    roles,
    canCreateDatabase: () => admin || grants.some((g) => g.privilege === "create-database"),
    canManageUsers: () => admin || grants.some((g) => g.privilege === "manage-users"),
    isAdmin: () => admin,
    canManage: (d, p = "") => has(3, d, p),
    canWrite: (d, p) => has(2, d, p),
    managesAnything: () =>
      admin || grants.some((g) => g.privilege === "manage" || g.privilege === "manage-users" || g.privilege === "create-database"),
  };
}

export const UNKNOWN: Permissions = {
  known: false,
  roles: [],
  canCreateDatabase: () => true,
  canManageUsers: () => true,
  isAdmin: () => true,
  canManage: () => true,
  canWrite: () => true,
  managesAnything: () => true,
};

/**
 * The user's permissions, from the server (decision `own-privileges`). If
 * the server cannot say, every action shows; the server still refuses what
 * is not allowed.
 */
export async function loadPermissions(client: Client): Promise<Permissions> {
  try {
    const p = await client.showPrivileges();
    return permissionsFrom(p.roles, p.grants);
  } catch {
    return UNKNOWN;
  }
}
