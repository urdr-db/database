import type { VariableValue } from "@urdr/client";

/** The external variables of a query tab, written one per line as the
 * shell's `\bind` takes them: `name = value` binds a string, and
 * `name as TYPE = value` another type, where TYPE is an atomic type such
 * as `xs:integer` or `xs:date`, `xml` for a document, or `json` for parsed
 * JSON. A name in a namespace is written `Q{uri}name`. A leading `$` is allowed; blank lines and lines starting with `#`
 * are left out. A query that does not declare a variable ignores it. */
export function parseVariables(text: string | undefined): { variables: Record<string, VariableValue>; error?: string } {
  const variables: Record<string, VariableValue> = {};
  for (const [i, raw] of (text ?? "").split("\n").entries()) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const m = /^\$?((?:Q\{[^}]*\})?[A-Za-z_][\w.-]*)(?:\s+as\s+([A-Za-z_][\w.-]*(?::[A-Za-z_][\w.-]*)?))?\s*=(.*)$/.exec(line);
    if (!m) return { variables, error: `Variable line ${i + 1} should read "name = value" or "name as xs:integer = value".` };
    const [, name, type, rest] = m as unknown as [string, string, string | undefined, string];
    const value = rest.trim();
    if (!type || type === "xs:string") variables[name] = value;
    else if (type === "xml") variables[name] = { xml: value };
    else if (type === "json") variables[name] = { json: value };
    else if (type.includes(":")) variables[name] = { type, lexical: value };
    else return { variables, error: `Variable line ${i + 1}: "${type}" is not a type; use xs:integer, xs:date, xml or json, for example.` };
  }
  return { variables };
}
