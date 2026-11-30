// What the desktop app (work package ST-15, `clients/desktop`) does for
// Studio in place of the browser: connections to servers opened by its
// native code, which send no web origin, so servers need no
// `--allow-origin`, and with self-signed certificates accepted once per
// server in a system dialog; and projects in real folders on every
// system, not only in Chromium. Used only in the desktop build (`DESKTOP`
// in `app.ts`); the browser builds leave this code out. A connection can
// also go through an SSH host: the app runs the system's `ssh` for it
// (`clients/desktop/src-tauri/src/ssh.rs`), and Studio only names the host.
import { Channel, invoke } from "@tauri-apps/api/core";

/** What the app says about an open socket. */
type SocketEvent = { event: "closed"; code: number; reason: string } | { event: "error"; message: string };

/** Why the app could not open a socket. */
type ConnectError =
  | { kind: "untrusted"; server: string; fingerprint: string; changed: boolean; reason: string }
  | { kind: "failed"; message: string };

/** The message of an error the app's command returned. */
export function nativeMessage(e: unknown): string {
  if (e && typeof e === "object") {
    const c = e as Partial<ConnectError & { message: string }>;
    if (c.kind === "untrusted") return `The certificate of ${c.server} was not accepted.`;
    if (typeof c.message === "string") return c.message;
  }
  return e instanceof Error ? e.message : String(e);
}

/** The schema at the `https` address `url`, as text, downloaded by the
 * app (`clients/desktop/src-tauri/src/download.rs`): the window's policy
 * lets it contact only the app. Throws with the reason, in words that
 * follow the address. */
export function downloadSchema(url: string): Promise<string> {
  return invoke<string>("schema_download", { url }).catch((e: unknown) => {
    throw new Error(nativeMessage(e));
  });
}

/**
 * A WebSocket whose connection the app holds. It behaves as the parts of
 * `WebSocket` that `@urdr/client` uses do (`openSocket` there).
 */
export class NativeSocket {
  binaryType: BinaryType = "arraybuffer";
  protocol = "";
  readonly url: string;
  onopen: ((e: Event) => void) | null = null;
  onmessage: ((e: MessageEvent) => void) | null = null;
  onerror: ((e: Event) => void) | null = null;
  onclose: ((e: CloseEvent) => void) | null = null;
  /** Why the socket did not open, once it failed to. */
  failure: string | undefined;
  private id: number | undefined;
  private closed = false;

  /** `ssh` names the SSH host to connect through, such as `you@server`;
   * `url` is then the server's address as that host sees it. */
  constructor(url: URL, protocol: string, ssh?: string) {
    this.url = url.href;
    const onData = new Channel<ArrayBuffer>();
    onData.onmessage = (data) => {
      if (!this.closed) this.onmessage?.(new MessageEvent("message", { data }));
    };
    const onEvent = new Channel<SocketEvent>();
    onEvent.onmessage = (e) => {
      if (e.event === "error") this.onerror?.(new Event("error"));
      else this.end(e.code, e.reason);
    };
    invoke<{ id: number; protocol: string }>("socket_open", { url: this.url, protocol, ssh: ssh || null, onData, onEvent }).then(
      (opened) => {
        this.id = opened.id;
        this.protocol = opened.protocol;
        if (this.closed) void invoke("socket_close", { id: opened.id });
        else this.onopen?.(new Event("open"));
      },
      (e: unknown) => {
        this.failure = nativeMessage(e);
        this.onerror?.(new Event("error"));
        this.end(1006, this.failure);
      },
    );
  }

  send(bytes: Uint8Array): void {
    if (this.id === undefined || this.closed) throw new Error("the connection is not open");
    void invoke("socket_send", bytes, { headers: { socket: String(this.id) } }).catch((e: unknown) => {
      this.onerror?.(new Event("error"));
      this.end(1006, nativeMessage(e));
    });
  }

  close(): void {
    if (this.id !== undefined && !this.closed) void invoke("socket_close", { id: this.id });
    this.closed = true;
  }

  private end(code: number, reason: string) {
    if (this.closed && code !== 1006) return;
    this.closed = true;
    this.onclose?.(new CloseEvent("close", { code, reason }));
  }
}

// Folders. The app lets Studio into folders the user picked in the
// system's dialog, and nowhere else. A folder project's handle here
// behaves as the parts of the File System Access API's handles that
// `folderStore.ts` uses do, so the same code serves both. A handle is a
// plain record of the folder's path, so IndexedDB keeps it; `revive`
// turns the copy IndexedDB gives back into a handle again.

interface FolderErrorBody {
  name: string;
  message: string;
}

async function call<T>(command: string, args?: Record<string, unknown> | Uint8Array, headers?: Record<string, string>): Promise<T> {
  try {
    return await invoke<T>(command, args, headers ? { headers } : undefined);
  } catch (e) {
    const body = e as Partial<FolderErrorBody>;
    if (body && typeof body.name === "string" && typeof body.message === "string") throw new DOMException(body.message, body.name);
    throw e;
  }
}

/** A native handle as IndexedDB keeps it. */
interface NativeRecord {
  kind: "file" | "directory";
  name: string;
  nativePath: string;
}

function join(dir: string, name: string): string {
  if (!name || name === "." || name === ".." || /[/\\]/.test(name)) throw new TypeError(`${name} is not a file name`);
  const sep = dir.includes("\\") && !dir.includes("/") ? "\\" : "/";
  return dir.endsWith(sep) ? dir + name : dir + sep + name;
}

class NativeFile {
  readonly kind = "file" as const;
  constructor(
    readonly name: string,
    readonly nativePath: string,
  ) {}

  async getFile(): Promise<File> {
    const stat = await call<{ size: number; modified: number }>("folder_stat", { path: this.nativePath });
    const path = this.nativePath;
    const name = this.name;
    // Read only when asked for: walking a folder needs only the dates.
    const bytes = () => call<ArrayBuffer>("folder_read", { path });
    return {
      name,
      size: stat.size,
      lastModified: stat.modified,
      type: "",
      arrayBuffer: bytes,
      text: async () => new TextDecoder().decode(await bytes()),
    } as unknown as File;
  }

  async createWritable(): Promise<{ write(data: string | Blob | File): Promise<void>; close(): Promise<void> }> {
    const parts: Uint8Array[] = [];
    return {
      write: async (data) => {
        parts.push(typeof data === "string" ? new TextEncoder().encode(data) : new Uint8Array(await data.arrayBuffer()));
      },
      close: async () => {
        const all = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
        let at = 0;
        for (const p of parts) {
          all.set(p, at);
          at += p.length;
        }
        await call("folder_write", all, { path: encodeURIComponent(this.nativePath) });
      },
    };
  }

  async isSameEntry(other: { nativePath?: string }): Promise<boolean> {
    return other.nativePath === this.nativePath;
  }
}

class NativeDirectory {
  readonly kind = "directory" as const;
  constructor(
    readonly name: string,
    readonly nativePath: string,
  ) {}

  async *values(): AsyncIterable<NativeFile | NativeDirectory> {
    for (const e of await call<{ name: string; kind: "file" | "directory" }[]>("folder_list", { path: this.nativePath })) {
      const path = join(this.nativePath, e.name);
      yield e.kind === "directory" ? new NativeDirectory(e.name, path) : new NativeFile(e.name, path);
    }
  }

  private async kindOf(name: string): Promise<"file" | "directory" | undefined> {
    try {
      return (await call<{ kind: "file" | "directory" }>("folder_stat", { path: join(this.nativePath, name) })).kind;
    } catch (e) {
      if (e instanceof DOMException && e.name === "NotFoundError") return undefined;
      throw e;
    }
  }

  async getDirectoryHandle(name: string, options?: { create?: boolean }): Promise<NativeDirectory> {
    const path = join(this.nativePath, name);
    const kind = await this.kindOf(name);
    if (kind === "file") throw new DOMException(`${name} is a file`, "TypeMismatchError");
    if (!kind) {
      if (!options?.create) throw new DOMException(`${name} is not there`, "NotFoundError");
      await call("folder_mkdir", { path });
    }
    return new NativeDirectory(name, path);
  }

  async getFileHandle(name: string, options?: { create?: boolean }): Promise<NativeFile> {
    const path = join(this.nativePath, name);
    const kind = await this.kindOf(name);
    if (kind === "directory") throw new DOMException(`${name} is a folder`, "TypeMismatchError");
    if (!kind) {
      if (!options?.create) throw new DOMException(`${name} is not there`, "NotFoundError");
      await call("folder_write", new Uint8Array(), { path: encodeURIComponent(path) });
    }
    return new NativeFile(name, path);
  }

  async removeEntry(name: string, options?: { recursive?: boolean }): Promise<void> {
    await call("folder_remove", { path: join(this.nativePath, name), recursive: options?.recursive ?? false });
  }

  async isSameEntry(other: { nativePath?: string }): Promise<boolean> {
    return other.nativePath === this.nativePath;
  }

  // The user allowed the folder by picking it; the app remembers that.
  async queryPermission(): Promise<PermissionState> {
    return "granted";
  }

  async requestPermission(): Promise<PermissionState> {
    return "granted";
  }

}

/** Lets the user pick a folder in the system's dialog. */
export async function pickNativeFolder(): Promise<FileSystemDirectoryHandle> {
  const picked = await call<{ path: string; name: string } | null>("folder_pick");
  // As the browser's picker does when the user cancels.
  if (!picked) throw new DOMException("The user did not pick a folder.", "AbortError");
  return new NativeDirectory(picked.name, picked.path) as unknown as FileSystemDirectoryHandle;
}

/** A folder handle read back from IndexedDB, made whole again. */
export function revive(handle: FileSystemDirectoryHandle): FileSystemDirectoryHandle {
  const r = handle as unknown as Partial<NativeRecord>;
  if (handle instanceof NativeDirectory || typeof r.nativePath !== "string" || typeof r.name !== "string") return handle;
  return new NativeDirectory(r.name, r.nativePath) as unknown as FileSystemDirectoryHandle;
}
