// The database path written at a place in a query: the string argument of
// `collection("…")`, `doc("…")` and the like, for the editor's right-click
// menu ("Show in Browse", "Use as context").

export interface PathAt {
  /** "collection" for collection() and uri-collection(), else "document". */
  kind: "collection" | "document";
  database: string;
  /** Within the database; "" for the database itself. */
  path: string;
}

const CALL = /\b(?:fn:)?(collection|uri-collection|doc|doc-available)\(\s*(["'])([^"'\n]*)\2/g;

/** The path in the call whose string is at `pos` of `text`, if any. Only
 * the line around `pos` is read. */
export function pathAt(text: string, pos: number): PathAt | undefined {
  const start = text.lastIndexOf("\n", pos - 1) + 1;
  const endAt = text.indexOf("\n", pos);
  const line = text.slice(start, endAt < 0 ? text.length : endAt);
  const at = pos - start;
  for (const m of line.matchAll(CALL)) {
    if (at < m.index || at > m.index + m[0].length) continue;
    const [database, ...rest] = m[3]!.replace(/^\/+|\/+$/g, "").split("/");
    if (!database) return undefined;
    return { kind: m[1] === "collection" || m[1] === "uri-collection" ? "collection" : "document", database, path: rest.join("/") };
  }
  return undefined;
}
