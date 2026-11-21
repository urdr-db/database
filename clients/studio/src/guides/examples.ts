// The queries in the guide's code blocks that Studio can open in a new tab:
// a block marked `xquery`, or the first query typed in a shell session
// (`urdr>` lines). A session's `\context` carries on to the blocks after it
// on the same page, as it does in the shell.
import type { DocumentRef } from "@urdr/client";
import type { Block } from "./markdown";

export interface Example {
  text: string;
  context: DocumentRef | null;
}

/** The example of each code block of a page, by block, in page order. */
export function examples(blocks: Block[]): Map<Block, Example> {
  const out = new Map<Block, Example>();
  let context: DocumentRef | null = null;
  const visit = (list: Block[]) => {
    for (const b of list) {
      if (b.kind === "quote") visit(b.blocks);
      else if (b.kind === "list") b.items.forEach(visit);
      else if (b.kind === "code") {
        if (b.lang === "xquery" || b.lang === "xq") {
          out.set(b, { text: b.text.replace(/\s*$/, "\n"), context: null });
        } else if (!b.lang && /^urdr> /m.test(b.text)) {
          const found = session(b.text, context);
          context = found.context;
          if (found.query) out.set(b, { text: found.query, context: found.queryContext });
        }
      }
    }
  };
  visit(blocks);
  return out;
}

function session(text: string, start: DocumentRef | null) {
  let context = start;
  let query: string | undefined;
  let queryContext: DocumentRef | null = null;
  let current: string[] | undefined;
  for (const line of text.split("\n")) {
    const prompt = /^urdr> (.*)$/.exec(line);
    const more = /^\s*\.\.> ?(.*)$/.exec(line);
    if (prompt) {
      current = undefined;
      const input = prompt[1]!.trim();
      const set = /^\\context\s+(\S+)(?:\s+(\S+))?/.exec(input);
      if (set) context = set[1] === "off" || !set[2] ? null : { database: set[1]!, path: set[2] };
      else if (!input.startsWith("\\") && query === undefined) {
        current = [input];
        queryContext = context;
      }
    } else if (more && current) {
      current.push(more[1]!);
    } else if (current) {
      query = current.join("\n");
      current = undefined;
    }
    if (current && /;\s*$/.test(current[current.length - 1]!)) {
      query = current.join("\n");
      current = undefined;
    }
  }
  if (current && query === undefined) query = current.join("\n");
  return { context, query: query === undefined ? undefined : query.replace(/;\s*$/, "") + "\n", queryContext };
}
