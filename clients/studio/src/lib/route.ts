// Where the user is in Studio, as the address's hash, so that the browser's
// Back and Forward buttons move between Studio's pages and places, and an
// address can be reloaded or kept as a bookmark (decision
// `studio-history`). The hash, not the path, holds it: Studio is static
// files, served under /studio/ by the server or from any site, so a path
// the server does not know would not load after a reload.
//
//   #/home  #/query  #/projects  #/admin  #/logs
//   #/browse  #/browse/<database>/<collection path>?doc=<name>
//   #/guides/<file>

export type Page = "home" | "query" | "projects" | "browse" | "admin" | "logs" | "guides";

const PAGES: readonly Page[] = ["home", "query", "projects", "browse", "admin", "logs", "guides"];

export interface Route {
  page: Page;
  /** Browse: the database, collection and document shown. */
  database?: string;
  path?: string;
  document?: string;
  /** Guides: the page's file. */
  guide?: string;
}

const enc = (s: string) => s.split("/").map(encodeURIComponent).join("/");

/** The hash for `route`. */
export function toHash(route: Route): string {
  if (route.page === "browse" && route.database) {
    const where = [route.database, route.path].filter(Boolean).map((s) => enc(s!)).join("/");
    return `#/browse/${where}${route.document ? `?doc=${encodeURIComponent(route.document)}` : ""}`;
  }
  if (route.page === "guides" && route.guide) return `#/guides/${enc(route.guide)}`;
  return `#/${route.page}`;
}

/** The route a hash names, or undefined for one that is not Studio's. */
export function fromHash(hash: string): Route | undefined {
  const m = /^#\/([a-z]+)(?:\/([^?]*))?(?:\?(.*))?$/.exec(hash);
  if (!m || !PAGES.includes(m[1] as Page)) return undefined;
  const page = m[1] as Page;
  let rest: string[];
  try {
    rest = (m[2] ?? "").split("/").filter(Boolean).map(decodeURIComponent);
  } catch {
    return { page };
  }
  if (page === "browse" && rest.length) {
    const document = new URLSearchParams(m[3] ?? "").get("doc") ?? undefined;
    return { page, database: rest[0], path: rest.slice(1).join("/"), ...(document ? { document } : {}) };
  }
  if (page === "guides" && rest.length) return { page, guide: rest.join("/") };
  return { page };
}

/** Whether two hashes differ only in the document previewed, which
 * replaces the history entry rather than adding one. */
export function sameExceptDocument(a: string, b: string): boolean {
  const base = (h: string) => h.replace(/\?.*$/, "");
  return a !== b && base(a) === base(b);
}
