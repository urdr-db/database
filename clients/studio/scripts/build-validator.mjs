// Builds Urdr's validators for the browser (crate urdr-validate-wasm,
// decision `offline-validation`) into src/validator/pkg, where Studio's
// schema check of project files loads them from. Needs Rust with the
// wasm32-unknown-unknown target and wasm-bindgen-cli of the version the
// crate pins; `cargo xtask build-wasm` says how to install it.
//
// `npm run build` runs this first, so every build has the check. Where
// there is no Rust, as in the Docker image's Studio stage, a module built
// beforehand (`cargo xtask build-wasm clients/studio/src/validator/pkg`)
// is used as it is. A development server without the module still runs:
// project files are then not checked against their schemas.
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const studio = join(dirname(fileURLToPath(import.meta.url)), "..");
const out = join(studio, "src", "validator", "pkg");
const built = existsSync(join(out, "urdr_validate_wasm_bg.wasm"));
const shell = process.platform === "win32";
const cargo = spawnSync("cargo", ["--version"], { stdio: "ignore", shell });
if (cargo.status !== 0) {
  if (built) {
    console.log("No Rust here: using the schema validator built before, in src/validator/pkg.");
    process.exit(0);
  }
  console.error("Building Studio needs its schema validator: install Rust, or build it elsewhere with `cargo xtask build-wasm clients/studio/src/validator/pkg`.");
  process.exit(1);
}
const result = spawnSync("cargo", ["xtask", "build-wasm", out], { cwd: join(studio, "..", ".."), stdio: "inherit", shell });
process.exit(result.status ?? 1);
