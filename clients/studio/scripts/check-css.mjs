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
//
// And it fails on a coloured line that could sit on a rounded corner
// (docs/studio/design.md, "No coloured border on a rounded box"): a border,
// an outline or a ring drawn with box-shadow may only use the neutral
// colours below. A focused field's own border turns `focus-border`, and
// other focus is the `focus-line` ring of the same colour; a selected or matched
// thing is marked by its fill. A line on a box that is never rounded, such
// as a tab's underline, carries a comment with the word "square" on its
// line. Studio's editor themes, in its TypeScript, are checked the same way.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const dir = fileURLToPath(new URL("../src/styles/", import.meta.url));
const src = fileURLToPath(new URL("../src/", import.meta.url));
const errors = [];

/** Properties that draw a line around or along a box. */
const LINES = /^(border(-(top|right|bottom|left|block|inline)(-(start|end))?)?(-color)?|outline(-color)?|box-shadow)$/;
/** The colours such a line may have: neutral hairlines, the surface (which
 * fills a tab's outward corners), the float shadows and the focus colour
 * (a field's border, or the 1 px ring). */
const NEUTRAL = new Set(["--border", "--strong", "--line", "--surface", "--bg", "--float", "--float-low", "--focus-line", "--focus-border", "--accent-ring"]);

/** Why `value` of line property `property` breaks the rule, or undefined. */
function colouredLine(property, value) {
  const v = value.trim().toLowerCase();
  if (/^(0|none|transparent|inherit|initial|unset)$/.test(v)) return undefined;
  if (property.startsWith("border") && !/(var\(|#|rgb|hsl|color-mix|currentcolor|\b(red|blue|green|black|white)\b)/.test(v)) return undefined;
  const vars = [...v.matchAll(/var\((--[a-z0-9-]+)/g)].map((m) => m[1]);
  const bad = vars.filter((n) => !NEUTRAL.has(n));
  if (bad.length) return bad.join(", ");
  // A literal colour: only translucent white (a hairline on the login
  // illustration) is neutral.
  const literal = v.replace(/var\([^)]*\)/g, "").match(/#[0-9a-f]{3,8}|rgba?\([^)]*\)|hsla?\([^)]*\)|color-mix\([^;]*|currentcolor/g) ?? [];
  const off = literal.filter((c) => !/^rgba\(\s*255\s*,\s*255\s*,\s*255\s*,/.test(c));
  return off.length ? off.join(", ") : undefined;
}

for (const name of readdirSync(dir).filter((n) => n.endsWith(".css"))) {
  const raw = readFileSync(join(dir, name), "utf8");
  // Lines whose line is on a box that is never rounded.
  const square = new Set(raw.split("\n").flatMap((l, i) => (/\/\*[^*]*\bsquare\b/.test(l) ? [i + 1] : [])));
  // Comments become spaces, so line numbers stay right.
  const text = raw.replace(/\/\*[\s\S]*?\*\//g, (c) => c.replace(/[^\n]/g, " "));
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
        if (LINES.test(bare) && !square.has(line)) {
          const why = colouredLine(bare, prelude.slice(prelude.indexOf(":") + 1));
          if (why) errors.push(`${name}:${line}: "${bare}" draws a coloured line (${why}); a rounded box is marked by its fill, focus by the focus-border colour, see "No coloured border on a rounded box" in docs/studio/design.md`);
        }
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
// The editor's themes: `border…`, `outline` and `boxShadow` keys in the
// TypeScript of src/, written as CSS strings.
function* sources(d) {
  for (const n of readdirSync(d)) {
    const p = join(d, n);
    if (statSync(p).isDirectory()) yield* sources(p);
    else if (/\.tsx?$/.test(n)) yield p;
  }
}
for (const file of sources(src)) {
  readFileSync(file, "utf8")
    .split("\n")
    .forEach((l, i) => {
      if (/\/\/.*\bsquare\b/.test(l)) return;
      for (const m of l.matchAll(/\b(border(?:Top|Right|Bottom|Left)?(?:Color)?|outline(?:Color)?|boxShadow)\s*:\s*"([^"]*)"/g)) {
        const property = m[1].replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`);
        const why = colouredLine(property, m[2]);
        if (why) errors.push(`${file.slice(src.length - 4)}:${i + 1}: "${m[1]}" draws a coloured line (${why}); see "No coloured border on a rounded box" in docs/studio/design.md`);
      }
    });
}

for (const e of errors) console.error(e);
process.exit(errors.length ? 1 : 0);
