// Names a query tab from its text, without asking anyone: what the query
// counts or searches, which elements it returns, and where from. For
// example `count(collection('library/books')//book)` is "count book in
// books". Tabs the user renamed keep their name.

/** Functions whose name says more than the path they read. */
const VERBS: Record<string, string> = {
  count: "count",
  sum: "sum",
  avg: "average",
  min: "min",
  max: "max",
  "distinct-values": "distinct",
  "ft:search": "search",
  exists: "exists",
  empty: "empty",
};

const LONGEST = 32;

function clip(s: string): string {
  const t = s.replace(/\s+/g, " ").trim();
  return t.length > LONGEST ? `${t.slice(0, LONGEST - 1).trimEnd()}…` : t;
}

/** A short name for a query, or "" when it has nothing to name. */
export function tabName(query: string): string {
  const body = query
    .replace(/\(:[\s\S]*?:\)/g, " ")
    .replace(/^\s*xquery\s+version\s+"[^"]*"(\s+encoding\s+"[^"]*")?\s*;/, "")
    .trim();
  if (!body) return "";

  // Where it reads from: the last step of a collection or document name.
  const source = /\b(?:collection|doc|uri-collection)\(\s*(["'])([^"']+)\1\s*\)/.exec(body);
  const where = source ? source[2]!.replace(/\/+$/, "").split("/").pop()! : "";

  // Strings would confuse the path below, so they go first.
  const code = body.replace(/"[^"]*"|'[^']*'/g, '""');
  const verb = /^([a-z][\w-]*(?::[\w-]+)?)\s*\(/.exec(code)?.[1];

  // The first path, and the element it ends on.
  // A closing tag such as `</square>` is not a path.
  const path = /(?<!<)((?:\/\/?(?:@?[A-Za-z_*][\w.:-]*)(?:\[[^\]]*\])*)+)/.exec(code)?.[1];
  const steps = path
    ? path
        .replace(/\[[^\]]*\]/g, "")
        .split("/")
        .filter((s) => s && s !== "*")
    : [];
  const last = steps[steps.length - 1] ?? "";
  const parent = steps[steps.length - 2];
  const what = last.startsWith("@") ? (parent ? `${last.slice(1)} of ${parent}` : last.slice(1)) : last;

  if (what) {
    const words = [verb && VERBS[verb], what, where && `in ${where}`].filter(Boolean);
    return clip(words.join(" "));
  }
  // No path: the first line that says something.
  const line = body.split("\n").find((l) => l.trim()) ?? "";
  return clip(line);
}
