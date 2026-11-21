// Fails the build when a style rule is nested in another, or a block is
// left open. Studio's CSS does not nest rules: a missing "}" would make the
// build nest every later rule in the open one, silently, as happened to
// the Guides page's styles in 0.1.1.
//
// It also fails on a vendor-prefixed copy of a property the same rule
// declares, such as -webkit-backdrop-filter beside backdrop-filter. The
// build adds the prefixes browsers need; given both, it keeps only the
// later one, so in 0.1.1 the menus' glass was not blurred in Chrome or
// Firefox.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const dir = fileURLToPath(new URL("../src/styles/", import.meta.url));
const errors = [];
for (const name of readdirSync(dir).filter((n) => n.endsWith(".css"))) {
  // Comments become spaces, so line numbers stay right.
  const text = readFileSync(join(dir, name), "utf8").replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, " "));
  const open = []; // [kind, line] of each open block
  const declared = new Map(); // property -> line, in the innermost rule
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
      declared.clear();
      prelude = "";
    } else if (c === "}" || c === ";") {
      const property = /^\s*(-[a-z]+-)?([a-z-]+)\s*:/.exec(prelude);
      if (property && open.at(-1)?.[0] === "rule") {
        const [, prefix, bare] = property;
        const twin = prefix ? bare : [...declared.keys()].find((k) => k.endsWith(`-${bare}`) && k.startsWith("-"));
        if (twin && declared.has(twin)) {
          const prefixed = prefix ? prefix + bare : twin;
          errors.push(`${name}:${line}: "${prefixed}" beside "${prefixed.replace(/^-[a-z]+-/, "")}"; write only the unprefixed one, the build adds the prefixes`);
        }
        declared.set(prefix ? prefix + bare : bare, line);
      }
      if (c === "}") {
        if (!open.pop()) errors.push(`${name}:${line}: "}" closes nothing`);
        declared.clear();
      }
      prelude = "";
    } else {
      prelude += c;
    }
  }
  for (const [, at] of open) errors.push(`${name}: the block opened on line ${at} is not closed`);
}
for (const e of errors) console.error(e);
process.exit(errors.length ? 1 : 0);
