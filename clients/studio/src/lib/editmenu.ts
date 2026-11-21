// The text actions of Studio's right-click menu where nothing under the
// pointer has a menu of its own (docs/studio/design.md, "Right-click"):
// Cut, Copy, Paste and Select all in a field or the query editor, Copy on
// selected text, and Copy link on a link. Opening the menu moves the focus
// into it, so each action first puts back the focus and the selection it
// was opened on.
import type { MenuEntry } from "../components/Menu";

const mac = typeof navigator !== "undefined" && navigator.platform.startsWith("Mac");
const key = (k: string) => (mac ? `⌘${k}` : `Ctrl+${k}`);

type Field = HTMLInputElement | HTMLTextAreaElement;

/** Inputs whose text can be selected and edited (not checkboxes and the like). */
function textField(el: Element | null): Field | undefined {
  if (el instanceof HTMLTextAreaElement) return el;
  if (el instanceof HTMLInputElement && ["text", "search", "url", "email", "tel", "password", "number", ""].includes(el.type)) return el;
  return undefined;
}

export function textActions(target: EventTarget | null): MenuEntry[] {
  const el = target instanceof Element ? target : null;
  const field = textField(el?.closest("input, textarea") ?? null);
  const editable = !field ? (el?.closest<HTMLElement>('[contenteditable="true"]') ?? undefined) : undefined;
  const selection = window.getSelection();
  const range = selection && selection.rangeCount > 0 ? selection.getRangeAt(0).cloneRange() : undefined;
  const items: MenuEntry[] = [];

  if (field || editable) {
    const start = field?.selectionStart ?? null;
    const end = field?.selectionEnd ?? null;
    const selected = field ? start !== null && end !== null && end > start : Boolean(range && !range.collapsed && editable?.contains(range.commonAncestorContainer));
    const readOnly = field ? field.readOnly || field.disabled : false;
    // Puts back the focus and the selection the menu was opened on.
    const restore = () => {
      if (field) {
        field.focus();
        if (start !== null && end !== null) field.setSelectionRange(start, end);
      } else if (editable) {
        editable.focus();
        if (range) {
          const s = window.getSelection();
          s?.removeAllRanges();
          s?.addRange(range);
        }
      }
    };
    const run = (command: string, value?: string) => {
      restore();
      document.execCommand(command, false, value);
    };
    const secret = field instanceof HTMLInputElement && field.type === "password";
    items.push(
      { label: "Cut", hint: key("X"), disabled: !selected || readOnly || secret, onSelect: () => run("cut") },
      { label: "Copy", hint: key("C"), disabled: !selected || secret, onSelect: () => run("copy") },
      {
        label: "Paste",
        hint: key("V"),
        disabled: readOnly || !navigator.clipboard?.readText,
        onSelect: () => {
          void navigator.clipboard.readText().then(
            (text) => run("insertText", text),
            () => restore(),
          );
        },
      },
      "-",
      {
        label: "Select all",
        hint: key("A"),
        onSelect: () => {
          restore();
          if (field) field.select();
          else document.execCommand("selectAll");
        },
      },
    );
  } else if (range && !range.collapsed && selection) {
    const text = selection.toString();
    items.push({ label: "Copy", hint: key("C"), onSelect: () => void navigator.clipboard?.writeText(text) });
  }

  const link = el?.closest<HTMLAnchorElement>("a[href]");
  if (link && /^https?:/.test(link.href)) {
    if (items.length) items.push("-");
    items.push(
      { label: "Open link in a new tab", onSelect: () => window.open(link.href, "_blank", "noopener,noreferrer") },
      { label: "Copy link", onSelect: () => void navigator.clipboard?.writeText(link.href) },
    );
  }
  return items;
}
