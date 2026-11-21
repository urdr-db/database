// The Markdown the guide is written in, as React elements: headings,
// paragraphs, lists, block quotes, tables, code blocks and rules, with
// inline code, strong, emphasis and links. Nothing is set as raw HTML.
import { Fragment, type ReactNode } from "react";

export type Block =
  | { kind: "heading"; level: number; text: string; id: string }
  | { kind: "paragraph"; text: string }
  | { kind: "code"; lang: string; text: string }
  | { kind: "quote"; blocks: Block[] }
  | { kind: "list"; ordered: boolean; start: number; items: Block[][] }
  | { kind: "table"; head: string[]; align: ("left" | "right" | "center" | undefined)[]; rows: string[][] }
  | { kind: "rule" };

const LIST = /^(\s*)([-*+]|\d+[.)])\s+/;
const FENCE = /^\s*(```+|~~~+)\s*([\w-]*)/;
const indent = (l: string) => l.length - l.trimStart().length;

/** A heading's anchor, as GitHub makes it. */
export function slug(text: string): string {
  return plain(text)
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s_-]/gu, "")
    .replace(/\s/g, "-");
}

/** Inline Markdown as plain text. */
export function plain(text: string): string {
  return text
    .replace(/`([^`]*)`/g, "$1")
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/(\*\*|__)(.+?)\1/g, "$2")
    .replace(/(\*|_)(.+?)\1/g, "$2");
}

const cells = (line: string) =>
  line
    .trim()
    .replace(/^\|/, "")
    .replace(/\|$/, "")
    .split(/(?<!\\)\|/)
    .map((c) => c.trim().replace(/\\\|/g, "|"));

export function parse(markdown: string): Block[] {
  const ids = new Map<string, number>();
  return blocks(markdown.replace(/\r\n?/g, "\n").split("\n"), ids);
}

function blocks(lines: string[], ids: Map<string, number>): Block[] {
  const out: Block[] = [];
  let i = 0;
  const blank = (l: string | undefined) => l === undefined || !l.trim();
  while (i < lines.length) {
    const line = lines[i]!;
    if (blank(line)) {
      i++;
      continue;
    }
    const fence = FENCE.exec(line);
    if (fence) {
      const by = indent(line);
      const body: string[] = [];
      i++;
      while (i < lines.length && !lines[i]!.trim().startsWith(fence[1]!)) body.push(lines[i++]!.slice(by));
      i++;
      out.push({ kind: "code", lang: fence[2]!.toLowerCase(), text: body.join("\n") });
      continue;
    }
    const heading = /^(#{1,6})\s+(.*?)\s*#*\s*$/.exec(line);
    if (heading) {
      const text = heading[2]!;
      let id = slug(text);
      const n = ids.get(id) ?? 0;
      ids.set(id, n + 1);
      if (n) id = `${id}-${n}`;
      out.push({ kind: "heading", level: heading[1]!.length, text, id });
      i++;
      continue;
    }
    if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) {
      out.push({ kind: "rule" });
      i++;
      continue;
    }
    if (/^\s*>/.test(line)) {
      const body: string[] = [];
      while (i < lines.length && /^\s*>/.test(lines[i]!)) body.push(lines[i++]!.replace(/^\s*>\s?/, ""));
      out.push({ kind: "quote", blocks: blocks(body, ids) });
      continue;
    }
    if (line.trim().startsWith("|") && /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/.test(lines[i + 1] ?? "")) {
      const head = cells(line);
      const align = cells(lines[i + 1]!).map((c) => (c.startsWith(":") && c.endsWith(":") ? "center" : c.endsWith(":") ? "right" : c.startsWith(":") ? "left" : undefined));
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length && lines[i]!.trim().startsWith("|")) rows.push(cells(lines[i++]!));
      out.push({ kind: "table", head, align, rows });
      continue;
    }
    const marker = LIST.exec(line);
    if (marker) {
      const base = marker[1]!.length;
      const ordered = /\d/.test(marker[2]!);
      const sibling = (l: string) => {
        const m = LIST.exec(l);
        return m && m[1]!.length === base && /\d/.test(m[2]!) === ordered ? m : undefined;
      };
      const items: string[][] = [];
      while (i < lines.length) {
        const l = lines[i]!;
        const m = sibling(l);
        const item = items[items.length - 1];
        if (m) {
          items.push([l.slice(m[0].length)]);
        } else if (blank(l)) {
          // A blank line ends the list unless more of it follows.
          let j = i + 1;
          while (j < lines.length && blank(lines[j])) j++;
          const next = lines[j];
          if (next === undefined || !(indent(next) > base || sibling(next))) break;
          item!.push("");
        } else if (indent(l) > base) {
          item!.push(l.slice(Math.min(marker[0].length, indent(l))));
        } else if (item && !blank(item[item.length - 1]) && !/^(#|>|\||```|~~~)/.test(l.trim()) && !LIST.test(l)) {
          // A lazy line of the item's paragraph.
          item.push(l.trim());
        } else break;
        i++;
      }
      out.push({ kind: "list", ordered, start: ordered ? parseInt(marker[2]!, 10) : 1, items: items.map((body) => blocks(body, ids)) });
      continue;
    }
    const para: string[] = [];
    while (
      i < lines.length &&
      !blank(lines[i]) &&
      !FENCE.test(lines[i]!) &&
      !/^#{1,6}\s/.test(lines[i]!) &&
      !/^\s*>/.test(lines[i]!) &&
      !(para.length && LIST.test(lines[i]!))
    )
      para.push(lines[i++]!.trim());
    out.push({ kind: "paragraph", text: para.join(" ") });
  }
  return out;
}

export interface RenderOptions {
  /** Renders a link; `href` is as written. */
  link(href: string, children: ReactNode, key: number): ReactNode;
  /** Renders a code block. */
  code(block: Extract<Block, { kind: "code" }>, key: number): ReactNode;
}

/** Inline Markdown as React nodes. */
export function inline(text: string, o: RenderOptions): ReactNode[] {
  const out: ReactNode[] = [];
  const re = /`([^`]+)`|\[([^\]]+)\]\(([^)\s]+)\)|<(https?:\/\/[^>\s]+)>|(\*\*|__)(.+?)\5|(?<![\w*])([*_])(?!\s)(.+?)(?<!\s)\7(?![\w*])/g;
  let at = 0;
  let k = 0;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    if (m.index > at) out.push(text.slice(at, m.index));
    at = m.index + m[0].length;
    if (m[1] !== undefined) out.push(<code key={k++}>{m[1]}</code>);
    else if (m[2] !== undefined) out.push(o.link(m[3]!, inline(m[2], o), k++));
    else if (m[4] !== undefined) out.push(o.link(m[4], m[4], k++));
    else if (m[6] !== undefined) out.push(<strong key={k++}>{inline(m[6], o)}</strong>);
    else out.push(<em key={k++}>{inline(m[8]!, o)}</em>);
  }
  if (at < text.length) out.push(text.slice(at));
  return out;
}

export function render(list: Block[], o: RenderOptions): ReactNode {
  return list.map((b, k) => {
    switch (b.kind) {
      case "heading": {
        const H = `h${Math.min(b.level, 6)}` as "h1";
        return (
          <H key={k} id={b.id}>
            {inline(b.text, o)}
          </H>
        );
      }
      case "paragraph":
        return <p key={k}>{inline(b.text, o)}</p>;
      case "code":
        return o.code(b, k);
      case "quote":
        return <blockquote key={k}>{render(b.blocks, o)}</blockquote>;
      case "rule":
        return <hr key={k} />;
      case "list": {
        const items = b.items.map((item, j) => (
          <li key={j}>
            {item.length === 1 && item[0]!.kind === "paragraph" ? inline(item[0]!.text, o) : render(item, o)}
          </li>
        ));
        return b.ordered ? (
          <ol key={k} start={b.start === 1 ? undefined : b.start}>
            {items}
          </ol>
        ) : (
          <ul key={k}>{items}</ul>
        );
      }
      case "table":
        return (
          <div key={k} className="table-scroll">
            <table>
              <thead>
                <tr>
                  {b.head.map((c, j) => (
                    <th key={j} style={{ textAlign: b.align[j] }}>
                      {inline(c, o)}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {b.rows.map((r, j) => (
                  <tr key={j}>
                    {r.map((c, n) => (
                      <td key={n} style={{ textAlign: b.align[n] }}>
                        {inline(c, o)}
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        );
      default:
        return <Fragment key={k} />;
    }
  });
}
