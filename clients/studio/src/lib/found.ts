// What a tab's Found panel lists (ST-12c), in the bottom panel: the nodes
// an XPath expression found, the pointers to an id, or the declarations
// and references of a name in a stylesheet or query. A click on an entry
// goes to it in the text, or opens the module it is in.

export interface FoundItem {
  /** Where it is in the text: an offset, or a line and column; line 0
   * for a value, which has no place. */
  from?: number;
  /** Where it ends, when the entry is a name to select. */
  to?: number;
  line: number;
  column: number;
  /** What it is: a path such as `/TEI/text/body/p[2]`, `#p1`, or a value's kind. */
  label: string;
  /** The start of its text, or the value. */
  text: string;
  /** The module it is in, when not the tab's own: its URI, and its name
   * as shown. */
  uri?: string;
  where?: string;
}

export interface Found {
  kind: "xpath" | "pointers" | "definitions" | "references";
  /** What was looked for, such as "Pointers to #p1" or the expression. */
  title: string;
  items: FoundItem[];
  /** How many there were in all; more than `items` when cut short. */
  total: number;
  /** Why nothing could be found, such as an XPath error. */
  error?: string;
  /** While the expression runs. */
  running?: boolean;
}
