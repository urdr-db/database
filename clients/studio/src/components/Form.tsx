// Shared layout for the fields of a form, in a dialog, a popover or a page
// (docs/studio/design.md, "Forms in dialogs"). Every field's control takes
// the full width it is given: `.field` stretches its input, drop-down or
// prefixed input, so a dialog needs no width of its own for them.
import type { ReactNode } from "react";

/**
 * Short related fields side by side, such as a password and the password
 * again, or a name and its kind: two equal columns, one above the other
 * when the form is too narrow for both.
 *
 * Only for fields whose values are short. A field expected to hold a long
 * value (a path, a URL, a list of element names, a description, a query)
 * takes a row of its own, outside any `FieldRow`.
 */
export function FieldRow({ children }: { children: ReactNode }) {
  return <div className="field-row">{children}</div>;
}
