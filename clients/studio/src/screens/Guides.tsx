// The user guide inside Studio: docs/guide, read when Studio is built. The
// list on the left follows the guide's README, with its groups as folders;
// the page's outline is on the right. An example query opens in a new
// query tab with the icon button at its corner.
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { DocumentRef } from "@urdr/client";
import { Icon } from "../components/Icon";
import { PanelHead } from "../components/PanelHead";
import { Splitter } from "../components/Splitter";
import { codeKind, highlighted } from "../editor/highlight";
import { GUIDE, ORDER, PAGES, resolve, type GuideItem } from "../guides/content";
import { examples } from "../guides/examples";
import { inline, parse, plain, render, type RenderOptions } from "../guides/markdown";
import { EXPLORER, explorerName, useStoredSize } from "../lib/layout";
import { loadOpenGroups, saveOpenGroups } from "../lib/storage";

export interface GuidesProps {
  /** A page to show, such as Home asks for. */
  goto?: { file: string; n: number };
  onQuery(text: string, context: DocumentRef | null): void;
  /** Told the page's file whenever another page shows. */
  onPage?(file: string): void;
}

/** A group is known by its name, and remembered open by its path of names. */
/** How far each level of the list is indented. A page's name lines up with
 * a group's name beside it, past the group's chevron (12px and a 6px gap). */
const STEP = 16;
const FOLDER_INDENT = 6;
const PAGE_INDENT = FOLDER_INDENT + 12 + 6;

const itemKey = (i: GuideItem) => ("page" in i ? i.page.file : i.folder.name);

export function Guides({ goto, onQuery, onPage }: GuidesProps) {
  const [file, setFile] = useState(ORDER[0]?.file ?? "README.md");
  const paged = useRef(onPage);
  paged.current = onPage;
  useEffect(() => paged.current?.(file), [file]);
  const [anchor, setAnchor] = useState<string>();
  const [search, setSearch] = useState("");
  // Groups stay folded until the user opens one, and stay as they left them.
  const [opened, setOpened] = useState(loadOpenGroups);
  const [explorerWidth, setExplorerWidth] = useStoredSize(explorerName("guides"), EXPLORER, "explorer");
  const article = useRef<HTMLElement>(null);
  const [current, setCurrent] = useState<string>();

  const went = useRef(0);
  useEffect(() => {
    if (goto && goto.n !== went.current && PAGES.has(goto.file)) {
      went.current = goto.n;
      setFile(goto.file);
      setAnchor(undefined);
    }
  }, [goto]);

  const page = PAGES.get(file)!;
  const blocks = useMemo(() => parse(page.text), [page]);
  const runnable = useMemo(() => examples(blocks), [blocks]);
  const outline = blocks.flatMap((b) => (b.kind === "heading" && (b.level === 2 || b.level === 3) ? [b] : []));
  // The page's own title is shown once, above the text.
  const body = blocks[0]?.kind === "heading" && blocks[0].level === 1 ? blocks.slice(1) : blocks;

  const open = (to: string, at?: string) => {
    setFile(to);
    setAnchor(at);
    setSearch("");
  };

  // A new page starts at its top, or at the heading a link named.
  useEffect(() => {
    const el = article.current;
    if (!el) return;
    const target = anchor ? el.querySelector<HTMLElement>(`[id="${CSS.escape(anchor)}"]`) : null;
    if (target) target.scrollIntoView({ block: "start" });
    else el.scrollTop = 0;
  }, [file, anchor]);

  // The outline marks the section being read.
  useEffect(() => {
    const el = article.current;
    if (!el) return;
    const onScroll = () => {
      const top = el.getBoundingClientRect().top + 24;
      let at: string | undefined;
      for (const h of el.querySelectorAll<HTMLElement>("h2[id], h3[id]")) {
        if (h.getBoundingClientRect().top <= top) at = h.id;
      }
      setCurrent(at);
    };
    onScroll();
    el.addEventListener("scroll", onScroll);
    return () => el.removeEventListener("scroll", onScroll);
  }, [file]);

  const options: RenderOptions = {
    link: (href, children, key) => {
      const to = resolve(file, href);
      if ("url" in to)
        return (
          <a key={key} href={to.url} target="_blank" rel="noreferrer">
            {children}
          </a>
        );
      return (
        <a
          key={key}
          href={`#${to.anchor ?? ""}`}
          onClick={(e) => {
            e.preventDefault();
            if (to.page === file && to.anchor) {
              article.current?.querySelector(`[id="${CSS.escape(to.anchor)}"]`)?.scrollIntoView({ block: "start" });
            } else open(to.page, to.anchor);
          }}
        >
          {children}
        </a>
      );
    },
    code: (b, key) => {
      const example = runnable.get(b);
      return (
        <div key={key} className="guide-code">
          <pre>{highlighted(b.text, codeKind(b.lang, b.text))}</pre>
          {example && (
            <button
              type="button"
              className="btn icon open-query"
              aria-label="Open in a new query"
              title="Open in a new query"
              onClick={() => onQuery(example.text, example.context)}
            >
              <Icon name="query" badge="out" size={14} />
            </button>
          )}
        </div>
      );
    },
  };

  const q = search.trim().toLowerCase();
  const found = q ? ORDER.filter((p) => p.title.toLowerCase().includes(q) || plain(p.text).toLowerCase().includes(q)) : [];

  const item = (i: GuideItem, depth: number, key: string): ReactNode => {
    if ("page" in i)
      return (
        <button
          key={key}
          type="button"
          className="row guide"
          aria-current={i.page.file === file ? "page" : undefined}
          style={{ paddingLeft: PAGE_INDENT + depth * STEP }}
          onClick={() => open(i.page.file)}
        >
          <span className="name">{i.page.label}</span>
        </button>
      );
    const isOpen = opened.has(key);
    return (
      <div key={key} className="guide-folder">
        <button
          type="button"
          className="row folder"
          aria-expanded={isOpen}
          style={{ paddingLeft: FOLDER_INDENT + depth * STEP }}
          onClick={() =>
            setOpened((o) => {
              const n = new Set(o);
              if (!n.delete(key)) n.add(key);
              saveOpenGroups(n);
              return n;
            })
          }
        >
          <Icon name={isOpen ? "chevd" : "chev"} size={12} />
          <span className="name">{i.folder.name}</span>
        </button>
        {isOpen && i.folder.items.map((c) => item(c, depth + 1, `${key}/${itemKey(c)}`))}
      </div>
    );
  };

  return (
    <>
      <aside className="panel explorer guides-list" aria-label="Guides" style={{ flexBasis: explorerWidth }}>
        <PanelHead label="Guides" />
        <label className="search">
          <Icon name="search" size={13} />
          <input type="search" aria-label="Search the guides" placeholder="Search the guides" value={search} onChange={(e) => setSearch(e.target.value)} />
        </label>
        <nav aria-label="Guide pages" className="guide-pages">
          {q
            ? found.map((p) => item({ page: p }, 0, p.file))
            : GUIDE.map((i) => item(i, 0, itemKey(i)))}
          {q && found.length === 0 && <div className="empty">No page mentions “{search.trim()}”.</div>}
        </nav>
      </aside>
      <Splitter axis="x" label="Resize the guide list" value={explorerWidth} size={EXPLORER} onChange={setExplorerWidth} />
      <main className="panel guide-page">
        <article ref={article} className="guide-text" aria-label={page.title}>
          <span className="label">Guide</span>
          <h1>{inline(page.title, options)}</h1>
          {render(body, options)}
        </article>
        {outline.length > 0 && (
          <nav className="outline" aria-label="On this page">
            <span className="label">On this page</span>
            {outline.map((h) => (
              <a
                key={h.id}
                href={`#${h.id}`}
                className={h.level === 3 ? "sub" : undefined}
                aria-current={current === h.id ? "location" : undefined}
                onClick={(e) => {
                  e.preventDefault();
                  article.current?.querySelector(`[id="${CSS.escape(h.id)}"]`)?.scrollIntoView({ block: "start" });
                }}
              >
                {plain(h.text)}
              </a>
            ))}
          </nav>
        )}
      </main>
    </>
  );
}
