// Starts a real `urdr` server for the end-to-end tests. The binary comes
// from URDR_BIN, or the workspace's debug build (`cargo build -p urdr-server`).
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

export const PASSWORD = "studio test password";
/** The port `vite preview` serves the built app on for the tests. */
export const PREVIEW_PORT = 4174;
/** The port `vite preview` serves the offline app build on (ST-13 part 4). */
export const APP_PORT = 4175;
const repo = fileURLToPath(new URL("../../../", import.meta.url));
const dist = fileURLToPath(new URL("../dist/", import.meta.url));

function binary(): string {
  const bin = process.env.URDR_BIN ?? join(repo, "target", "debug", process.platform === "win32" ? "urdr.exe" : "urdr");
  if (!existsSync(bin)) throw new Error(`urdr binary not found at ${bin}; run \`cargo build -p urdr-server\` or set URDR_BIN`);
  return bin;
}

export async function startServer(): Promise<{ port: number; dataDir: string; folderRoot: string; stop: () => void }> {
  const dataDir = mkdtempSync(join(tmpdir(), "urdr-studio-"));
  // A folder root, outside the data directory, under which administrators
  // may open folders to queries; `letters` is there to open.
  const folderRoot = realpathSync(mkdtempSync(join(tmpdir(), "urdr-studio-folders-")));
  mkdirSync(join(folderRoot, "letters"));
  execFileSync(binary(), ["init", "--data-dir", dataDir, "--self-signed"], {
    env: { ...process.env, URDR_ADMIN_PASSWORD: PASSWORD },
    stdio: "pipe",
  });
  // The server serves the built app itself under /studio/, and also lets
  // pages from `vite preview` connect.
  const args = ["serve", "--data-dir", dataDir, "--listen", "127.0.0.1:0", "--studio", dist];
  args.push("--allow-origin", `http://localhost:${PREVIEW_PORT}`);
  // The offline app logs in from its own address, as it would from its site.
  args.push("--allow-origin", `http://localhost:${APP_PORT}`);
  // A schema site from the configuration, which Studio shows as fixed.
  args.push("--allow-schema-host", "tei-c.org");
  args.push("--allow-folder-root", folderRoot);
  const child = spawn(binary(), args, {
    stdio: ["ignore", "pipe", "inherit"],
  });
  const port = await new Promise<number>((resolve, reject) => {
    let out = "";
    child.stdout.on("data", (b: Buffer) => {
      out += b.toString();
      const m = /listening on [^\s]*:(\d+)/.exec(out);
      if (m) resolve(Number(m[1]));
    });
    child.once("exit", (code) => reject(new Error(`urdr exited with ${code}`)));
  });
  return { port, dataDir, folderRoot, stop: () => child.kill("SIGKILL") };
}
