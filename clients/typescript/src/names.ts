// Names of external variables and stylesheet parameters, as callers write
// them: `word` (no namespace) or `Q{uri}word`, as the shell's `\bind` does.

/** A variable's name split into its namespace URI and local name. */
export interface VariableName {
  namespaceUri: string;
  localName: string;
}

/**
 * Splits `word` or `Q{uri}word` into namespace URI and local name. A plain
 * name has no namespace; `Q{}word` names no namespace too. Throws
 * `RangeError` for a `Q{` without its `}` or without a local name.
 */
export function variableName(name: string): VariableName {
  if (!name.startsWith("Q{")) return { namespaceUri: "", localName: name };
  const end = name.indexOf("}");
  if (end < 0) throw new RangeError(`${name}: a Q{uri} name needs a "}"`);
  const localName = name.slice(end + 1);
  if (!localName) throw new RangeError(`${name}: a Q{uri} name needs a local name after the "}"`);
  return { namespaceUri: name.slice(2, end), localName };
}
