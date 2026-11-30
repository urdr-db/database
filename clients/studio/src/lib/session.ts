import { connectWebSocket, SUBPROTOCOL, UrdrError, websocketUrl, type Client } from "@urdr/client";
import { begin, failure, logged } from "./requests";
import { serverUrl } from "./servers";
import { DESIGN, DESKTOP } from "./app";
import { NativeSocket } from "./desktop";

export interface Session {
  client: Client;
  name: string;
  address: string;
  user: string;
  /** The server's colour, from its saved entry. */
  color: string;
  /** The SSH host the desktop app connects through, if any. */
  ssh?: string;
}

/** How to log in: the password, or a login token this tab kept. */
export type Secret = { password: string } | { token: string };

/** Opens a connection and logs in; rejects with the server's error. */
export async function openSession(name: string, address: string, user: string, secret: Secret, color: string, ssh?: string): Promise<Session> {
  const resumed = "token" in secret;
  // Only the desktop app can go through SSH.
  const via = DESKTOP && ssh?.trim() ? ssh.trim() : undefined;
  const end = begin({ action: resumed ? "Log in again" : "Log in", detail: `${user} at ${address.trim()}${via ? ` through SSH ${via}` : ""}` });
  // Design mode (`npm run design`): the stand-in server with sample data,
  // whatever the address and password. The test is written out here, not
  // as `DESIGN`, so that other builds drop the import of the stand-in.
  if (import.meta.env.MODE === "design") {
    const { designClient } = await import("../design/client");
    end({ outcome: "ok" });
    return { client: logged(designClient(user.trim() || "admin")), name, address, user, color };
  }
  // The desktop app opens the connection in its native code (ST-15).
  let native: NativeSocket | undefined;
  try {
    const client = await connectWebSocket({
      url: serverUrl(address),
      username: user,
      ...(resumed ? { password: "", token: secret.token } : { password: secret.password }),
      ...(DESKTOP ? { openSocket: (url: URL, protocol: string) => (native = new NativeSocket(url, protocol, via)) as unknown as WebSocket } : {}),
    });
    end({ outcome: "ok" });
    return { client: logged(client), name, address, user, color, ...(via ? { ssh: via } : {}) };
  } catch (e) {
    // The app says why a connection failed; a browser never does.
    const err = native?.failure ? new Error(native.failure) : e;
    end({ ...failure(err), error: describeError(err) });
    throw err;
  }
}

// Staying logged in across a reload (decision `login-tokens`). After a
// login, Studio asks the server for a login token and keeps it, with what
// it needs to log in again, in session storage: that belongs to this tab
// alone, outlives a reload and is cleared when the tab closes. A token
// lasts an hour, so Studio swaps it for a fresh one every half hour while
// the tab is open, and revokes it on Log out. The password is never kept.
const KEPT = "urdr-studio.session";

/** How often a kept token is swapped for a fresh one. */
export const RENEW_EVERY_MS = 30 * 60 * 1000;

interface KeptSession {
  name: string;
  address: string;
  user: string;
  color: string;
  ssh?: string;
  token: string;
}

function sessionStore(): Storage | undefined {
  try {
    return globalThis.sessionStorage;
  } catch {
    return undefined;
  }
}

/** Design mode opens logged in to the stand-in server, as `?as=NAME` says
 * (`admin` when it does not); `?login` shows the login screen instead. */
function designSession(): KeptSession | undefined {
  if (!DESIGN) return undefined;
  const q = new URLSearchParams(globalThis.location?.search ?? "");
  if (q.has("login")) return undefined;
  return { name: "Design stand-in", address: "design.local", user: q.get("as") || "admin", color: "#0f6b55", token: "design-token" };
}

function keptSession(): KeptSession | undefined {
  try {
    const v = (JSON.parse(sessionStore()?.getItem(KEPT) ?? "null") ?? designSession()) as Partial<KeptSession> | null;
    if (
      typeof v?.name !== "string" ||
      typeof v.address !== "string" ||
      typeof v.user !== "string" ||
      typeof v.color !== "string" ||
      typeof v.token !== "string"
    ) {
      return undefined;
    }
    if (v.ssh !== undefined && typeof v.ssh !== "string") return undefined;
    return v as KeptSession;
  } catch {
    return undefined;
  }
}

function writeKept(k: KeptSession): void {
  try {
    sessionStore()?.setItem(KEPT, JSON.stringify(k));
  } catch {
    // Storage full or refused: a reload asks for the password again.
  }
}

function dropKept(): void {
  try {
    sessionStore()?.removeItem(KEPT);
  } catch {
    // Nothing kept.
  }
}

/** This tab has a kept login to resume. */
export function hasKeptSession(): boolean {
  return keptSession() !== undefined;
}

/**
 * Asks for a fresh token and keeps it in place of the old one, which is
 * then revoked. A server before protocol 1.9 has no tokens: nothing is
 * kept, and a reload asks for the password as before. A refusal (the
 * password changed since this login) forgets the kept login.
 */
export async function renewToken(s: Session): Promise<void> {
  const old = keptSession();
  let token: string;
  try {
    ({ token } = await s.client.createToken());
  } catch (e) {
    if (e instanceof UrdrError) dropKept();
    return;
  }
  writeKept({ name: s.name, address: s.address, user: s.user, color: s.color, ...(s.ssh ? { ssh: s.ssh } : {}), token });
  if (old && old.token !== token) void s.client.revokeToken(old.token).catch(() => undefined);
}

/** Keeps `s` so that a reload of this tab logs in again. */
export function keepSession(s: Session): Promise<void> {
  dropKept();
  return renewToken(s);
}

/**
 * Logs out: forgets the kept token, revokes it on the server and closes
 * the connection. The revoke goes first, on the open connection, and is
 * given at most two seconds.
 */
export async function logOut(s: Session | undefined): Promise<void> {
  const k = keptSession();
  dropKept();
  if (!s) return;
  if (k) {
    const revoked = s.client.revokeToken(k.token).catch(() => undefined);
    await Promise.race([revoked, new Promise((r) => setTimeout(r, 2000))]);
  }
  s.client.close();
}

let resuming: Promise<Session | undefined> | undefined;

/**
 * Logs in again with the kept token, once per page load, and swaps it for
 * a fresh one. Resolves to `undefined` when there is none or it no longer
 * works; a token the server refused is forgotten, one for a server that
 * cannot be reached right now is kept for the next reload.
 */
export function resumeSession(): Promise<Session | undefined> {
  resuming ??= (async () => {
    const k = keptSession();
    if (!k) return undefined;
    try {
      const s = await openSession(k.name, k.address, k.user, { token: k.token }, k.color, k.ssh);
      await renewToken(s);
      return s;
    } catch (e) {
      if (e instanceof UrdrError) dropKept();
      return undefined;
    }
  })();
  return resuming;
}

/** A readable message for anything a connection attempt throws. */
export function describeError(e: unknown): string {
  if (e instanceof Error) return e.message;
  if (typeof Event !== "undefined" && e instanceof Event) return "the server could not be reached";
  return String(e);
}

/**
 * Whether a server answers at `address`: a WebSocket opens there within
 * `ms`, and closes again without logging in. The offline app's start
 * screen asks this of the saved servers, to show the login only when one
 * can be reached.
 */
export function probeServer(address: string, ms = 3000): Promise<boolean> {
  if (DESIGN) return Promise.resolve(false);
  return new Promise((resolve) => {
    let socket: { close(): void; onopen: unknown; onerror: unknown; onclose: unknown } | undefined;
    let done = false;
    const end = (answered: boolean) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      try {
        socket?.close();
      } catch {
        // Already closed.
      }
      resolve(answered);
    };
    const timer = setTimeout(() => end(false), ms);
    try {
      const url = websocketUrl(serverUrl(address));
      const s = DESKTOP ? new NativeSocket(url, SUBPROTOCOL) : new WebSocket(url, SUBPROTOCOL);
      socket = s;
      s.onopen = () => end(true);
      s.onerror = () => end(false);
      s.onclose = () => end(false);
    } catch {
      end(false);
    }
  });
}
