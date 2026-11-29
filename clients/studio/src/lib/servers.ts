// Saved servers, kept in the browser's local storage: address, user and
// label, never a password. Local storage is plain text that any script on
// the page can read, so the browser's own password manager keeps passwords
// instead (the connect form is a normal login form).

export interface SavedServer {
  name: string;
  address: string;
  user: string;
  /** One of {@link SERVER_COLOURS}; marks the title bar while connected. */
  color: string;
  /** The desktop app only: the SSH host to connect through, such as
   * `you@server` or a `Host` from `~/.ssh/config`. `address` is then
   * where Urdr is as that host sees it, usually `localhost:7878`. */
  ssh?: string;
  lastUsed?: number;
}

/** The colours a server can have. Every server has one. */
export const SERVER_COLOURS: readonly { name: string; value: string }[] = [
  { name: "Pine", value: "#0f6b55" },
  { name: "Lake", value: "#0e6684" },
  { name: "Iris", value: "#4b57b8" },
  { name: "Plum", value: "#8a3fa0" },
  { name: "Rust", value: "#a4521f" },
  { name: "Ochre", value: "#8f6f1f" },
];

const isColour = (v: unknown): v is string => SERVER_COLOURS.some((c) => c.value === v);

/** The first colour no saved server uses yet, or the first one. */
export function freeColour(list: SavedServer[]): string {
  return (SERVER_COLOURS.find((c) => !list.some((s) => s.color === c.value)) ?? SERVER_COLOURS[0]!).value;
}

const KEY = "urdr-studio.servers";

/** Keeps only the fields Studio saves, dropping anything else. */
function clean(v: unknown, i: number): SavedServer | undefined {
  if (typeof v !== "object" || v === null) return undefined;
  const o = v as Record<string, unknown>;
  if (typeof o.address !== "string" || typeof o.user !== "string") return undefined;
  // Servers saved before colours existed get one by their place in the list.
  const color = isColour(o.color) ? o.color : SERVER_COLOURS[i % SERVER_COLOURS.length]!.value;
  const s: SavedServer = { name: typeof o.name === "string" ? o.name : o.address, address: o.address, user: o.user, color };
  if (typeof o.ssh === "string" && o.ssh.trim()) s.ssh = o.ssh.trim();
  if (typeof o.lastUsed === "number") s.lastUsed = o.lastUsed;
  return s;
}

/**
 * The saved servers. Studio 0.1.0 could save a password with a server; any
 * still stored are deleted here, the first time the list is read.
 */
export function loadServers(): SavedServer[] {
  let raw: unknown;
  try {
    raw = JSON.parse(localStorage.getItem(KEY) ?? "[]");
  } catch {
    return [];
  }
  if (!Array.isArray(raw)) return [];
  const list = raw.map((v, i) => clean(v, i)).filter((s): s is SavedServer => s !== undefined);
  if (raw.some((v) => typeof v === "object" && v !== null && ("password" in v || !isColour((v as SavedServer).color)))) store(list);
  return list;
}

function store(list: SavedServer[]) {
  localStorage.setItem(KEY, JSON.stringify(list));
}

const same = (a: SavedServer, b: SavedServer) => a.address === b.address && a.user === b.user && (a.ssh ?? "") === (b.ssh ?? "");

/** Saves or updates `s`, marks it as the last used, and returns the list. */
export function rememberServer(s: SavedServer): SavedServer[] {
  const list = loadServers().filter((o) => !same(o, s));
  list.unshift({ name: s.name, address: s.address, user: s.user, color: s.color, ...(s.ssh ? { ssh: s.ssh } : {}), lastUsed: Date.now() });
  store(list);
  return list;
}

/** Gives saved server `s` another colour, keeping its place in the list. */
export function recolourServer(s: SavedServer, color: string): SavedServer[] {
  const list = loadServers().map((o) => (same(o, s) ? { ...o, color } : o));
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
