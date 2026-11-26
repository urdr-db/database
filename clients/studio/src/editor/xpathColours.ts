// XPath in XML attributes, coloured as XPath (ST-12c): the attributes of
// XSLT and Schematron that hold an expression or pattern (`select`,
// `test`, `match`, `context` and the like), and, in a stylesheet, the
// `{…}` of an attribute value template. As in the Urðr-XML VS Code
// extension (syntaxes/xpath-attributes.injection.json and
// xpath-avt.injection.json), which colours the same attributes; keep the
// two in step.
import { parseMixed, type Input } from "@lezer/common";
import { LanguageSupport } from "@codemirror/language";
import { xml, xmlLanguage } from "@codemirror/lang-xml";
import { xqueryLanguage } from "./highlight";

/** The attributes that hold XPath, in any XML document, with or without
 * the `xsl:` prefix. */
export const EXPRESSION_ATTRIBUTE =
  /^(?:xsl:)?(?:select|test|match|use|group-by|group-adjacent|group-starting-with|group-ending-with|value|count|from|use-when|initial-value|context-item|xpath|with-params|namespace-context|for-each-item|for-each-source|as|context|path|subject)$/;

const XSLT_NS = "http://www.w3.org/1999/XSL/Transform";

/** The `{…}` of an attribute value template in `value` (which starts at
 * `from`), skipping `{{` and `}}` and braces inside string literals. */
export function templateRanges(value: string, from: number): Array<{ from: number; to: number }> {
  const out: Array<{ from: number; to: number }> = [];
  let i = 0;
  while (i < value.length) {
    const c = value[i]!;
    if (c === "{" && value[i + 1] === "{") i += 2;
    else if (c === "}" && value[i + 1] === "}") i += 2;
    else if (c !== "{") i++;
    else {
      const start = i + 1;
      let j = start;
      let quote = "";
      let depth = 0;
      for (; j < value.length; j++) {
        const d = value[j]!;
        if (quote) {
          if (d === quote) quote = "";
        } else if (d === '"' || d === "'") quote = d;
        else if (d === "{") depth++;
        else if (d === "}") {
          if (depth === 0) break;
          depth--;
        }
      }
      if (j > start && j < value.length) out.push({ from: from + start, to: from + j });
      i = j + 1;
    }
  }
  return out;
}

/** Whether the text read by `input` is a stylesheet: it declares XSLT's
 * namespace near its start. */
const stylesheets = new WeakMap<Input, boolean>();
function isStylesheet(input: Input): boolean {
  let known = stylesheets.get(input);
  if (known === undefined) stylesheets.set(input, (known = input.read(0, Math.min(input.length, 4096)).includes(XSLT_NS)));
  return known;
}

/** XML support that colours the XPath in attributes. */
export function xmlWithXPath(): LanguageSupport {
  const plain = xml();
  const language = xmlLanguage.configure({
    wrap: parseMixed((node, input) => {
      if (node.name !== "AttributeValue") return null;
      const from = node.from + 1;
      const to = input.read(node.to - 1, node.to) === input.read(node.from, from) && node.to - node.from > 1 ? node.to - 1 : node.to;
      if (to <= from) return null;
      const nameNode = node.node.parent?.getChild("AttributeName");
      const name = nameNode ? input.read(nameNode.from, nameNode.to) : "";
      if (EXPRESSION_ATTRIBUTE.test(name)) return { parser: xqueryLanguage.parser, overlay: [{ from, to }] };
      if (!isStylesheet(input)) return null;
      const value = input.read(from, to);
      if (!value.includes("{")) return null;
      const overlay = templateRanges(value, from);
      return overlay.length ? { parser: xqueryLanguage.parser, overlay } : null;
    }),
  });
  return new LanguageSupport(language, plain.support);
}
