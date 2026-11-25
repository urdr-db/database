// Edit and Manage (decision `studio-modes`): two views of the same Studio.
// Edit puts the server's administration away (Logs, Settings › Server,
// the server's numbers on Home, and backing up, compacting and creating
// databases in Browse); Manage shows everything. A mode never grants or
// takes away a right: the server still decides what each user may do.
//
// Without a server, or for a user who manages nothing, Studio is always in
// Edit and shows no switch. Anyone else gets the switch; Studio remembers
// the choice for each server and user in this browser, and starts in
// Manage the first time, so nothing an administrator knows disappears
// without them choosing it.
import type { Permissions } from "./perms";

export type Mode = "edit" | "manage";

const KEY = "urdr-studio.mode";

/** Who the choice is kept for: one server and one user on it. */
export interface ModeOwner {
  address: string;
  user: string;
}

const ownerKey = (o: ModeOwner) => `${o.user}@${o.address}`;

function read(): Record<string, Mode> {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? "{}") as unknown;
    return v && typeof v === "object" ? (v as Record<string, Mode>) : {};
  } catch {
    return {};
  }
}

/** Whether the user has anything Manage would show: the switch shows
 * only then. While Studio cannot tell, it assumes so, as it shows every
 * action then too. */
export function canManage(perms: Permissions): boolean {
  return !perms.known || perms.managesAnything();
}

/** The mode Studio shows `owner` with these permissions. */
export function modeFor(owner: ModeOwner | undefined, perms: Permissions): Mode {
  if (!owner || !canManage(perms)) return "edit";
  const kept = read()[ownerKey(owner)];
  return kept === "edit" ? "edit" : "manage";
}

/** Keeps `mode` as `owner`'s choice in this browser. */
export function keepMode(owner: ModeOwner, mode: Mode): void {
  try {
    localStorage.setItem(KEY, JSON.stringify({ ...read(), [ownerKey(owner)]: mode }));
  } catch {
    // Without storage the choice lasts until the page closes.
  }
}
