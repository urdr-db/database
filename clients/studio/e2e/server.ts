// Starts a real `urdr` server for the end-to-end tests. The binary comes
// from URDR_BIN, or the workspace's debug build (`cargo build -p urdr-server`).
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

export const PASSWORD = "studio test password";
const repo = fileURLToPath(new URL("../../../", import.meta.url));

function binary(): string {
  const bin = process.env.URDR_BIN ?? join(repo, "target", "debug", process.platform === "win32" ? "urdr.exe" : "urdr");
  if (!existsSync(bin)) throw new Error(`urdr binary not found at ${bin}; run \`cargo build -p urdr-server\` or set URDR_BIN`);
  return bin;
}

export async function startServer(): Promise<{ port: number; dataDir: string; stop: () => void }> {
  const dataDir = mkdtempSync(join(tmpdir(), "urdr-studio-"));
  execFileSync(binary(), ["init", "--data-dir", dataDir, "--self-signed"], {
    env: { ...process.env, URDR_ADMIN_PASSWORD: PASSWORD },
    stdio: "pipe",
  });
  const child = spawn(binary(), ["serve", "--data-dir", dataDir, "--listen", "127.0.0.1:0"], {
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
  return { port, dataDir, stop: () => child.kill("SIGKILL") };
}
