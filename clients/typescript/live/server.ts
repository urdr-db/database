// Starts a real `urdr` server for live tests. The binary comes from
// URDR_BIN, or the workspace's debug build (`cargo build -p urdr-server`).
import { spawn, execFileSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

export const PASSWORD = "live test password";
const repo = fileURLToPath(new URL("../../../../", import.meta.url));

export interface LiveServer {
  port: number;
  ca: string;
  dataDir: string;
  process: ChildProcess;
  stop(): Promise<void>;
}

export function binary(): string {
  const bin = process.env.URDR_BIN ?? join(repo, "target", "debug", process.platform === "win32" ? "urdr.exe" : "urdr");
  if (!existsSync(bin)) {
    throw new Error(`urdr binary not found at ${bin}; run \`cargo build -p urdr-server\` or set URDR_BIN`);
  }
  return bin;
}

/** Initializes a fresh data directory with a self-signed certificate. */
export function init(): string {
  const dataDir = mkdtempSync(join(tmpdir(), "urdr-live-"));
  execFileSync(binary(), ["init", "--data-dir", dataDir, "--self-signed"], {
    env: { ...process.env, URDR_ADMIN_PASSWORD: PASSWORD },
    stdio: "pipe",
  });
  return dataDir;
}

/** Starts `urdr serve` on a free port and waits until it listens, with
 * `flags` added to its command line. */
export async function serve(dataDir: string, flags: string[] = []): Promise<LiveServer> {
  // tei-c.org is a listed schema site, so plain http hints to it are
  // reported for the user to agree to; the tests download nothing.
  const child = spawn(binary(), ["serve", "--data-dir", dataDir, "--listen", "127.0.0.1:0", "--allow-schema-host", "tei-c.org", ...flags], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stderr = "";
  child.stderr!.on("data", (b: Buffer) => (stderr += b.toString()));
  const port = await new Promise<number>((resolve, reject) => {
    let out = "";
    child.stdout!.on("data", (b: Buffer) => {
      out += b.toString();
      const m = /listening on [^\s]*:(\d+)/.exec(out);
      if (m) resolve(Number(m[1]));
    });
    child.once("exit", (code) => reject(new Error(`urdr exited with ${code}: ${stderr}`)));
  });
  return {
    port,
    ca: readFileSync(join(dataDir, "tls", "server.crt"), "utf8"),
    dataDir,
    process: child,
    stop: () =>
      new Promise<void>((resolve) => {
        // Stopped already: by an earlier stop (a kill sets signalCode, not
        // exitCode) or on its own.
        if (child.exitCode !== null || child.signalCode !== null) return resolve();
        child.once("exit", () => resolve());
        child.kill("SIGKILL");
      }),
  };
}

export function cleanup(dataDir: string): void {
  rmSync(dataDir, { recursive: true, force: true });
}
