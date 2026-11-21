// Saved servers, kept in the browser's local storage. A password is saved
// only when the user ticks "Remember password" (work package ST-03).

export interface SavedServer {
  name: string;
  address: string;
  user: string;
  password?: string;
  lastUsed?: number;
}

const KEY = "urdr-studio.servers";

export function loadServers(): SavedServer[] {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return Array.isArray(v) ? (v as SavedServer[]) : [];
  } catch {
    return [];
  }
}

function store(list: SavedServer[]) {
  localStorage.setItem(KEY, JSON.stringify(list));
}

const same = (a: SavedServer, b: SavedServer) => a.address === b.address && a.user === b.user;

/** Saves or updates `s`, marks it as the last used, and returns the list. */
export function rememberServer(s: SavedServer): SavedServer[] {
  const list = loadServers().filter((o) => !same(o, s));
  list.unshift({ ...s, lastUsed: Date.now() });
  store(list);
  return list;
}

export function forgetServer(s: SavedServer): SavedServer[] {
  const list = loadServers().filter((o) => !same(o, s));
  store(list);
  return list;
}

/**
 * The WebSocket URL for what the user typed: `host:port`, `host`, or a full
 * `wss://` URL. Without a scheme the connection uses TLS. The client adds
 * the `/ratatoskr` path.
 */
export function serverUrl(address: string): string {
  const a = address.trim();
  if (/^wss?:\/\//i.test(a)) return a;
  if (/^https?:\/\//i.test(a)) return a.replace(/^http/i, "ws");
  return `wss://${a}`;
}

/** The HTTPS page for the same server, to accept a self-signed certificate. */
export function serverPage(address: string): string {
  return serverUrl(address).replace(/^ws/i, "http").replace(/\/ratatoskr\/?$/, "/");
}

/**
 * The address to suggest when nothing is saved: the page's own host when
 * Studio is served by the server (decision `studio-client`), else the
 * default port on this machine.
 */
export function defaultAddress(): string {
  if (location.protocol === "https:" && location.host) return location.host;
  return "localhost:7878";
}
