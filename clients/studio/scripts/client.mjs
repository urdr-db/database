// Builds the TypeScript client (`clients/typescript`) when Studio's
// development server starts, if its build is missing or older than its
// source. Studio uses the client from this repository through a file link
// (`"@urdr/client": "file:../typescript"`), not the copy published on npm,
// so `@urdr/client` resolves only once `clients/typescript/dist` exists:
// without it Vite fails with "Failed to resolve import "@urdr/client"".
import { spawnSync } from "node:child_process";
import { existsSync, readdirSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const client = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "typescript");
const built = join(client, "dist", "browser.js");

/** The newest change time of the files under `dir`. */
function newest(dir) {
  let t = 0;
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, e.name);
    t = Math.max(t, e.isDirectory() ? newest(path) : statSync(path).mtimeMs);
  }
  return t;
}

const sources = [join(client, "src"), join(client, "package.json"), join(client, "tsconfig.json")];
const changed = Math.max(...sources.filter(existsSync).map((p) => (statSync(p).isDirectory() ? newest(p) : statSync(p).mtimeMs)));
if (existsSync(built) && statSync(built).mtimeMs >= changed) process.exit(0);

const shell = process.platform === "win32";
const run = (args) => {
  console.log(`clients/typescript: npm ${args.join(" ")}`);
  const r = spawnSync("npm", args, { cwd: client, stdio: "inherit", shell });
  if (r.status !== 0) process.exit(r.status ?? 1);
};
if (!existsSync(join(client, "node_modules"))) run(["ci"]);
run(["run", "build"]);
