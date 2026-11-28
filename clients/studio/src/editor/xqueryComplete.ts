// What a query tab suggests: keywords, the server's built-in functions
// (`BUILTIN_FUNCTIONS` of the TypeScript client, made from the server's
// own table), the query's own functions
// and the variables bound before the cursor, and inside the string of
// `collection("…")` or `doc("…")` the databases, collections and
// documents the user may read.
import { startCompletion, type Completion, type CompletionContext, type CompletionResult, type CompletionSource } from "@codemirror/autocomplete";
import { BUILTIN_FUNCTIONS, type BuiltinFunction } from "@urdr/client";
import { withGhost } from "./complete";

export type { BuiltinFunction };

export const FUNCTIONS: readonly BuiltinFunction[] = BUILTIN_FUNCTIONS;

/** The namespaces of the prefixes Studio suggests; all are predeclared. */
export const PREFIXES: Record<string, string> = {
  fn: "http://www.w3.org/2005/xpath-functions",
  math: "http://www.w3.org/2005/xpath-functions/math",
  map: "http://www.w3.org/2005/xpath-functions/map",
  array: "http://www.w3.org/2005/xpath-functions/array",
  ft: "urn:urdr:ft",
  validate: "urn:urdr:validate",
  xpath: "urn:urdr:xpath",
  urdr: "urn:urdr",
  local: "http://www.w3.org/2005/xquery-local-functions",
};

export const KEYWORDS = [...new Set([
  "allowing", "ancestor", "ancestor-or-self", "and", "as", "ascending", "at", "attribute", "case", "cast", "castable",
  "catch", "child", "collation", "comment", "construction", "context", "copy-namespaces", "count", "declare",
  "default", "descendant", "descendant-or-self", "descending", "div", "document", "document-node", "element",
  "else", "empty", "empty-sequence", "encoding", "end", "eq", "every", "except", "external", "following",
  "following-sibling", "for", "function", "ge", "greatest", "group", "gt", "idiv", "if", "import", "in",
  "instance", "intersect", "is", "item", "lax", "le", "least", "let", "lt", "map", "array", "mod", "module",
  "namespace", "namespace-node", "ne", "next", "node", "of", "only", "option", "or", "order", "ordered",
  "ordering", "parent", "preceding", "preceding-sibling", "previous", "processing-instruction", "return",
  "satisfies", "schema", "schema-attribute", "schema-element", "self", "sliding", "some", "stable", "start",
  "strict", "switch", "text", "then", "to", "treat", "try", "tumbling", "typeswitch", "union", "unordered",
  "validate", "variable", "version", "when", "where", "window", "xquery",
  // XQuery Update Facility.
  "copy", "modify", "insert", "delete", "replace", "rename", "into", "first", "last", "before", "after",
  "with", "value", "nodes",
])];

/** Lists what the user may read, for names inside `collection("…")`. */
export interface Lister {
  databases(): Promise<string[]>;
  collection(database: string, path: string): Promise<{ collections: string[]; documents: string[] }>;
}

/** An entry that puts in `text` and opens the drop-down again, for what
 * follows a prefix or a collection. */
function andContinue(c: Omit<Completion, "apply">, text: string): Completion {
  return withGhost(
    {
      ...c,
      apply: (view, _c, from, to) => {
        view.dispatch({ changes: { from, to, insert: text }, selection: { anchor: from + text.length }, userEvent: "input.complete" });
        startCompletion(view);
      },
    },
    text,
  );
}

function arityText(f: { arities: number[]; variadicFrom?: number }): string {
  const fixed = f.arities.map(String);
  if (f.variadicFrom !== undefined) fixed.push(`${f.variadicFrom} or more`);
  if (!fixed.length) return "";
  const last = fixed.pop()!;
  const words = fixed.length ? `${fixed.join(", ")} or ${last}` : last;
  return `${words} argument${words === "1" ? "" : "s"}`;
}

/** An entry that puts in `name(` and `)`, the cursor between them unless
 * the function takes no arguments. */
export function functionCompletion(label: string, insert: string, takesNone: boolean, detail: string, info?: string, boost = 0): Completion {
  return withGhost(
    {
      label,
      detail,
      info,
      type: "function",
      boost,
      apply: (view, _c, from, to) => {
        const text = `${insert}()`;
        const cursor = from + text.length - (takesNone ? 0 : 1);
        view.dispatch({ changes: { from, to, insert: text }, selection: { anchor: cursor }, userEvent: "input.complete" });
      },
    },
    `${insert}(`,
  );
}

export function builtinCompletion(f: BuiltinFunction, prefixed: boolean): Completion {
  const name = prefixed ? `${f.prefix}:${f.name}` : f.name;
  const takesNone = f.arities.length === 1 && f.arities[0] === 0 && f.variadicFrom === undefined;
  const info = `${f.prefix}:${f.name}, ${arityText(f) || "no arguments"}. In ${PREFIXES[f.prefix]}${f.since === "1.0" ? "" : `, since XQuery ${f.since}`}.`;
  return functionCompletion(name, name, takesNone, arityText(f), info);
}

/** A function the query declares, with its parameters. */
export interface DeclaredFunction {
  name: string;
  params: string[];
}

/** Functions the query declares: `declare function local:f($a, $b)`. */
export function declaredFunctions(text: string): DeclaredFunction[] {
  const out: DeclaredFunction[] = [];
  const re = /\bdeclare\s+(?:%[\w:.-]+(?:\([^)]*\))?\s+)*function\s+([\w.-]+:[\w.-]+)\s*\(([^)]*)\)/g;
  for (let m; (m = re.exec(text)); ) {
    const params = [...m[2]!.matchAll(/\$([\w.-]+(?::[\w.-]+)?)/g)].map((p) => p[1]!);
    out.push({ name: m[1]!, params });
  }
  return out;
}

/** Variables bound before `pos`: declared, by for, let, some, every, count,
 * group by, window and catch clauses, and function parameters. */
export function variablesBefore(text: string, pos: number): string[] {
  const before = text.slice(0, pos);
  const names = new Set<string>();
  const add = (re: RegExp) => {
    for (const m of before.matchAll(re)) names.add(m[1]!);
  };
  add(/\bdeclare\s+variable\s+\$([\w.-]+(?::[\w.-]+)?)/g);
  // `$x in`, `$x :=`, `$x at`, `$x as …` and `at $i` cover for, let, some,
  // every, group by (`group by $k := …`) and typed bindings.
  add(/\$([\w.-]+(?::[\w.-]+)?)\s*(?:\bin\b|:=|\bat\b|\bas\b)/g);
  add(/\b(?:at|count|start|end|previous|next|by)\s+\$([\w.-]+(?::[\w.-]+)?)/g);
  for (const f of declaredFunctions(before)) for (const p of f.params) names.add(p);
  return [...names];
}

const VAR = /\$([\w.-]+(?::[\w.-]*)?)?$/;
const WORD = /[A-Za-z_][\w.-]*(?::[\w.-]*)?$/;
/** The string argument of a call that names a database path. */
const PATH = /\b(?:fn:)?(collection|doc|doc-available|uri-collection)\(\s*(["'])([^"']*)$/;

/** Inside a comment `(: … :)` or a string literal, before `pos`. */
export function inCommentOrString(text: string): boolean {
  let depth = 0;
  let quote: string | undefined;
  for (let i = 0; i < text.length; i++) {
    const c = text[i]!;
    if (quote) {
      if (c === quote) quote = text[i + 1] === quote ? (i++, quote) : undefined;
    } else if (c === "(" && text[i + 1] === ":") (depth++, i++);
    else if (depth && c === ":" && text[i + 1] === ")") (depth--, i++);
    else if (!depth && (c === '"' || c === "'")) quote = c;
  }
  return depth > 0 || quote !== undefined;
}

/** How long a listing is reused before it is asked for again. */
const LISTING_TTL = 10_000;

/** The completion source of query tabs; `lister` gives names on the server. */
export function xqueryCompletions(lister: () => Lister | undefined): CompletionSource {
  const cache = new Map<string, { at: number; value: Promise<Completion[]> }>();
  const cached = (key: string, load: () => Promise<Completion[]>) => {
    const hit = cache.get(key);
    if (hit && Date.now() - hit.at < LISTING_TTL) return hit.value;
    const value = load().catch(() => [] as Completion[]);
    cache.set(key, { at: Date.now(), value });
    return value;
  };

  async function paths(ctx: CompletionContext, call: string, typed: string): Promise<CompletionResult | null> {
    const list = lister();
    if (!list) return null;
    const slash = typed.lastIndexOf("/");
    const from = ctx.pos - (typed.length - slash - 1);
    const wantDocuments = call !== "collection" && call !== "uri-collection";
    let options: Completion[];
    if (slash < 0) {
      options = await cached("", async () =>
        (await list.databases()).map((d) => andContinue({ label: d, type: "namespace", detail: "database" }, `${d}/`)),
      );
    } else {
      const [database, ...rest] = typed.slice(0, slash).split("/");
      const path = rest.join("/");
      options = await cached(`${database}\n${path}`, async () => {
        const l = await list.collection(database!, path);
        const own = (full: string) => full.slice(full.lastIndexOf("/") + 1);
        return [
          ...l.collections.map((c) => andContinue({ label: own(c), type: "namespace", detail: "collection" }, `${own(c)}/`)),
          ...(wantDocuments ? l.documents.map((d) => ({ label: d, type: "text", detail: "document" })) : []),
        ];
      });
    }
    if (ctx.aborted) return null;
    return { from, options, validFor: /^[^"'/]*$/ };
  }

  return async (ctx) => {
    const before = ctx.state.doc.sliceString(Math.max(0, ctx.pos - 4000), ctx.pos);
    const path = PATH.exec(before);
    if (path) return paths(ctx, path[1]!, path[3]!);
    if (inCommentOrString(before)) return null;
    const text = ctx.state.doc.toString();

    const v = VAR.exec(before);
    if (v) {
      const typed = v[0].slice(1);
      const options = variablesBefore(text, ctx.pos - v[0].length)
        .filter((n) => n !== typed)
        .map((n) => ({ label: `$${n}`, type: "variable", detail: "variable", boost: 2 }));
      return { from: ctx.pos - v[0].length, options, validFor: /^\$[\w.:-]*$/ };
    }

    const w = WORD.exec(before);
    if (!w && !ctx.explicit) return null;
    // A name after `<` is a direct element constructor, not a function.
    const start = ctx.pos - (w?.[0].length ?? 0);
    if (/[<$@]$/.test(before.slice(0, before.length - (w?.[0].length ?? 0)))) return null;
    const word = w?.[0] ?? "";
    const declared = declaredFunctions(text);
    const colon = word.indexOf(":");
    let options: Completion[];
    if (colon >= 0) {
      const prefix = word.slice(0, colon);
      options = [
        ...FUNCTIONS.filter((f) => f.prefix === prefix).map((f) => builtinCompletion(f, true)),
        ...declared
          .filter((f) => f.name.startsWith(`${prefix}:`))
          .map((f) => functionCompletion(f.name, f.name, !f.params.length, `${f.params.length} argument${f.params.length === 1 ? "" : "s"}`, `Declared in this query: ${f.name}(${f.params.map((p) => `$${p}`).join(", ")})`, 1)),
      ];
      return { from: start, options, validFor: /^[\w.-]+:[\w.-]*$/ };
    }
    if (!ctx.explicit && word.length < 2) return null;
    options = [
      ...KEYWORDS.map((k) => ({ label: k, type: "keyword", boost: -1 })),
      ...FUNCTIONS.filter((f) => f.prefix === "fn").map((f) => builtinCompletion(f, false)),
      ...Object.keys(PREFIXES).map((p) => andContinue({ label: `${p}:`, type: "namespace", detail: "prefix", info: PREFIXES[p], boost: -2 }, `${p}:`)),
      ...declared.map((f) => functionCompletion(f.name, f.name, !f.params.length, `${f.params.length} argument${f.params.length === 1 ? "" : "s"}`, `Declared in this query: ${f.name}(${f.params.map((p) => `$${p}`).join(", ")})`, 1)),
    ];
    // Asked for with nothing typed (Ctrl/⌘.), the variables in scope come
    // first: they are what an expression most often goes on with.
    if (!word) options = [...variablesBefore(text, start).map((n) => ({ label: `$${n}`, type: "variable", detail: "variable", boost: 2 })), ...options];
    return { from: start, options, validFor: word ? /^[\w.-]*$/ : /^[\w.$-]*$/ };
  };
}
