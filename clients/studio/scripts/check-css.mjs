// Fails the build when a style rule is nested in another, or a block is
// left open. Studio's CSS does not nest rules: a missing "}" would make the
// build nest every later rule in the open one, silently, as happened to
// the Guides page's styles in 0.1.1.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const dir = fileURLToPath(new URL("../src/styles/", import.meta.url));
const errors = [];
for (const name of readdirSync(dir).filter((n) => n.endsWith(".css"))) {
  // Comments become spaces, so line numbers stay right.
  const text = readFileSync(join(dir, name), "utf8").replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, " "));
  const open = []; // [kind, line] of each open block
  let prelude = "";
  let line = 1;
  for (const c of text) {
    if (c === "\n") line++;
    if (c === "{") {
      const kind = prelude.trim().startsWith("@") ? "at-rule" : "rule";
      if (kind === "rule" && open.at(-1)?.[0] === "rule") {
        errors.push(`${name}:${line}: "${prelude.trim()}" is inside the rule opened on line ${open.at(-1)[1]}`);
      }
      open.push([kind, line]);
      prelude = "";
    } else if (c === "}") {
      if (!open.pop()) errors.push(`${name}:${line}: "}" closes nothing`);
      prelude = "";
    } else if (c === ";") {
      prelude = "";
    } else {
      prelude += c;
    }
  }
  for (const [, at] of open) errors.push(`${name}: the block opened on line ${at} is not closed`);
}
for (const e of errors) console.error(e);
process.exit(errors.length ? 1 : 0);
