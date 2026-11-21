// The plan EXPLAIN returns, read as a tree. The server writes one operator
// per line, its children indented two spaces under it (docs/query/
// evaluation.md); each operator is coloured by what it does.

export type PlanKind = "scan" | "index" | "filter" | "shape" | "plain";

export interface PlanNode {
  /** The operator, such as `IndexScan` or `AxisStep`. */
  op: string;
  /** The rest of the line, such as `#0 path-index //book`. */
  detail: string;
  kind: PlanKind;
  children: PlanNode[];
}

/** What the colours mean, in the order the legend lists them. */
export const PLAN_KINDS: { kind: Exclude<PlanKind, "plain">; name: string }[] = [
  { kind: "scan", name: "Reads documents" },
  { kind: "index", name: "Uses an index" },
  { kind: "filter", name: "Filters" },
  { kind: "shape", name: "Builds the result" },
];

const INDEX = new Set(["IndexScan", "RangeScan", "FullTextScan", "Value-index", "From", "Lower", "Upper"]);
const SCAN = new Set(["Path", "AxisStep", "Root", "ContextItem"]);
const FILTER = new Set([
  "Filter",
  "Where",
  "GeneralComparison",
  "ValueComparison",
  "NodeComparison",
  "And",
  "Or",
  "Some",
  "Every",
  "If",
  "Switch",
  "Typeswitch",
  "InstanceOf",
  "Castable",
  "Position",
  "Last",
]);
const PLAIN = new Set(["Literal", "Variable", "LocalVariable", "Empty", "FunctionRef", "Range", "Unary", "Cast", "TreatAs", "Lookup"]);
/** Calls that read stored documents. */
const READS = /^fn:(collection|doc|uri-collection|doc-available)#/;

export function planKind(op: string, detail: string): PlanKind {
  if (INDEX.has(op)) return "index";
  if (SCAN.has(op)) return "scan";
  if (op === "Call" && READS.test(detail)) return "scan";
  if (FILTER.has(op)) return "filter";
  if (PLAIN.has(op)) return "plain";
  return "shape";
}

/** Reads the plan text as a forest; a line indented deeper than the one
 * before it is that line's child. */
export function parsePlan(text: string): PlanNode[] {
  const roots: PlanNode[] = [];
  const stack: { depth: number; node: PlanNode }[] = [];
  for (const raw of text.split("\n")) {
    if (!raw.trim()) continue;
    const depth = raw.length - raw.trimStart().length;
    const line = raw.trim();
    const space = line.indexOf(" ");
    const op = space < 0 ? line : line.slice(0, space);
    const detail = space < 0 ? "" : line.slice(space + 1);
    const node: PlanNode = { op, detail, kind: planKind(op, detail), children: [] };
    while (stack.length && stack[stack.length - 1]!.depth >= depth) stack.pop();
    (stack.length ? stack[stack.length - 1]!.node.children : roots).push(node);
    stack.push({ depth, node });
  }
  return roots;
}
