// What a document tab's Found panel lists (ST-12c part 2), beside
// Problems in the bottom panel: the nodes an XPath expression found, or
// the pointers to an id. A click on an entry goes to it in the text.

export interface FoundItem {
  /** Where it is in the text: an offset, or a line and column; line 0
   * for a value, which has no place. */
  from?: number;
  line: number;
  column: number;
  /** What it is: a path such as `/TEI/text/body/p[2]`, `#p1`, or a value's kind. */
  label: string;
  /** The start of its text, or the value. */
  text: string;
}

export interface Found {
  kind: "xpath" | "pointers";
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
