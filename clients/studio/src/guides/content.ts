// The user guide (docs/guide), read into Studio when it is built. The
// guide's README lists the pages in order; a list item without a link is a
// folder of the items under it, and a sub-folder of docs/guide is a folder
// too. Pages the README does not list come last. A listed page is named in
// the list by its link text, which is shorter than its title.

export interface GuidePage {
  /** The file under docs/guide, such as `indexes.md` or `studio/tabs.md`. */
  file: string;
  title: string;
  /** The page's name in the guide list: the README's link text, which is
   * shorter than the title, or the title for a page the README does not
   * list. */
  label: string;
  text: string;
}

export interface GuideFolder {
  name: string;
  items: GuideItem[];
}

export type GuideItem = { page: GuidePage } | { folder: GuideFolder };

const RAW = import.meta.glob("../../../../docs/guide/**/*.md", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const PREFIX = "../../../../docs/guide/";

/** The page's first heading, or its file name. */
const titleOf = (file: string, text: string) => /^#\s+(.+)$/m.exec(text)?.[1]?.trim() ?? file.replace(/\.md$/, "");

export const PAGES: Map<string, GuidePage> = new Map(
  Object.entries(RAW)
    .map(([path, text]) => {
      const file = path.slice(PREFIX.length);
      const title = titleOf(file, text);
      return [file, { file, title, label: title, text }] as const;
    })
    .sort(([a], [b]) => a.localeCompare(b)),
);

/** The guide's front page. */
export const README = PAGES.get("README.md");

/** Reads the README's list under "## Pages" into items. */
function listed(readme: string, used: Set<string>): GuideItem[] {
  const section = /^## Pages\s*$([\s\S]*?)(?=^## |(?![\s\S]))/m.exec(readme)?.[1] ?? "";
  const root: GuideItem[] = [];
  const stack: { indent: number; items: GuideItem[] }[] = [{ indent: -1, items: root }];
  for (const line of section.split("\n")) {
    const m = /^(\s*)[-*]\s+(.*)$/.exec(line);
    if (!m) continue;
    const indent = m[1]!.length;
    while (stack.length > 1 && stack[stack.length - 1]!.indent >= indent) stack.pop();
    const parent = stack[stack.length - 1]!.items;
    const link = /^\[([^\]]+)\]\(([^)#]+)(?:#[^)]*)?\)/.exec(m[2]!);
    if (link) {
      const page = PAGES.get(link[2]!);
      if (page && !used.has(page.file)) {
        used.add(page.file);
        page.label = link[1]!.trim();
        parent.push({ page });
      }
    } else {
      const folder: GuideFolder = { name: m[2]!.replace(/[:.]\s*$/, "").trim(), items: [] };
      parent.push({ folder });
      stack.push({ indent, items: folder.items });
    }
  }
  return root;
}

function build(): GuideItem[] {
  const used = new Set<string>(["README.md"]);
  const items = README ? listed(README.text, used) : [];
  const folders = new Map<string, GuideFolder>();
  for (const page of PAGES.values()) {
    if (used.has(page.file)) continue;
    const slash = page.file.lastIndexOf("/");
    if (slash < 0) {
      items.push({ page });
      continue;
    }
    // A sub-folder's README names it and is not a page of its own.
    const dir = page.file.slice(0, slash);
    let folder = folders.get(dir);
    if (!folder) {
      const index = PAGES.get(`${dir}/README.md`);
      folder = { name: index ? index.title : dir.slice(dir.lastIndexOf("/") + 1), items: [] };
      folders.set(dir, folder);
      items.push({ folder });
    }
    if (!page.file.endsWith("/README.md")) folder.items.push({ page });
  }
  return items;
}

export const GUIDE: GuideItem[] = build();

/** Every page in the order the guide lists them. */
export const ORDER: GuidePage[] = (function flat(items: GuideItem[]): GuidePage[] {
  return items.flatMap((i) => ("page" in i ? [i.page] : flat(i.folder.items)));
})(GUIDE);

/** Where the guide is read on the web; links that leave it go there. */
const WEB = "https://github.com/silencesys/dh--urdr/blob/main/docs/guide/";

/** Where a link on page `from` leads: a guide page (with the heading it
 * names, if any) or a web address. */
export function resolve(from: string, href: string): { page: string; anchor?: string } | { url: string } {
  if (href.startsWith("#")) return { page: from, anchor: href.slice(1) };
  const url = new URL(href, WEB + from);
  if (url.href.startsWith(WEB)) {
    const file = decodeURIComponent(url.pathname.slice(new URL(WEB).pathname.length));
    if (PAGES.has(file)) return { page: file, anchor: url.hash ? decodeURIComponent(url.hash.slice(1)) : undefined };
  }
  return { url: url.href };
}
