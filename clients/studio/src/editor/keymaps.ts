// Keymap presets (issue #666): which keys run Studio's editor actions.
// Studio's own keys follow VS Code (ST-12); the Oxygen and XMLSpy presets
// put the actions on the keys people know from those XML editors. The
// choice is kept in the browser, like the theme.
//
// Every editor carries the keys of all presets, each binding active only
// while its preset is chosen, and above Studio's own keys, so a preset's
// key wins where both use it and Studio's keys work wherever a preset
// leaves them alone. Changing the preset needs no editor rebuilt.
import { Prec, type Extension } from "@codemirror/state";
import { keymap, type Command, type KeyBinding } from "@codemirror/view";
import { useSyncExternalStore } from "react";

export type KeymapPreset = "studio" | "oxygen" | "xmlspy";

export const PRESETS: { value: KeymapPreset; label: string; detail: string }[] = [
  { value: "studio", label: "Studio", detail: "Studio's own keys, the ones VS Code uses." },
  { value: "oxygen", label: "Oxygen", detail: "The keys of Oxygen XML Editor, such as Ctrl+E to surround with tags." },
  { value: "xmlspy", label: "XMLSpy", detail: "The keys of Altova XMLSpy, such as F8 to validate and F10 to transform." },
];

/** The editor actions a preset can put on keys. */
export type Action =
  | "surroundWithTags"
  | "surroundWithLastTag"
  | "deleteElementTags"
  | "splitElement"
  | "joinElements"
  | "renameElement"
  | "selectElement"
  | "goToMatchingTag"
  | "goToDefinition"
  | "findReferences"
  | "toggleComment"
  | "goToLine"
  | "format"
  | "check"
  | "run"
  | "moveLineUp"
  | "moveLineDown"
  | "copyLineUp"
  | "copyLineDown";

/** A key in CodeMirror's notation, with the one used on a Mac when it differs. */
interface Key {
  key: string;
  mac?: string;
}

/**
 * The keys each preset adds, on top of Studio's own. Studio's keys
 * themselves (Ctrl+E for Emmet, Ctrl+/ to comment, Ctrl+G to go to a
 * line, Shift+Alt+F to format, ...) live with the editors (`keys.ts`,
 * `documentEditor.ts`) and are listed here only so menus can name them.
 */
const KEYS: Record<KeymapPreset, Partial<Record<Action, Key>>> = {
  studio: {
    renameElement: { key: "F2" },
    goToMatchingTag: { key: "Mod-Shift-\\" },
    goToDefinition: { key: "F12" },
    findReferences: { key: "Shift-F12" },
    toggleComment: { key: "Mod-/" },
    goToLine: { key: "Ctrl-g" },
    format: { key: "Shift-Alt-f" },
    run: { key: "Mod-Enter" },
    moveLineUp: { key: "Alt-ArrowUp" },
    moveLineDown: { key: "Alt-ArrowDown" },
    copyLineUp: { key: "Shift-Alt-ArrowUp" },
    copyLineDown: { key: "Shift-Alt-ArrowDown" },
  },
  // Oxygen XML Editor's text mode.
  oxygen: {
    surroundWithTags: { key: "Mod-e" },
    surroundWithLastTag: { key: "Mod-/" },
    deleteElementTags: { key: "Alt-Shift-x", mac: "Mod-Alt-x" },
    splitElement: { key: "Alt-Shift-d", mac: "Ctrl-Alt-d" },
    joinElements: { key: "Alt-Shift-j", mac: "Mod-Alt-j" },
    renameElement: { key: "F2" },
    // Oxygen documents no keys for Select Element or Go to Matching Tag;
    // the latter keeps VS Code's Go to Bracket key, as in Studio's preset.
    goToMatchingTag: { key: "Mod-Shift-\\" },
    goToDefinition: { key: "F12" },
    findReferences: { key: "Shift-F12" },
    toggleComment: { key: "Mod-Shift-," },
    goToLine: { key: "Mod-l" },
    format: { key: "Mod-Shift-p" },
    run: { key: "Mod-Enter" },
    moveLineUp: { key: "Mod-Alt-ArrowUp" },
    moveLineDown: { key: "Mod-Alt-ArrowDown" },
    copyLineUp: { key: "Ctrl-Shift-ArrowUp", mac: "Alt-Shift-ArrowUp" },
    copyLineDown: { key: "Ctrl-Shift-ArrowDown", mac: "Alt-Shift-ArrowDown" },
  },
  // XMLSpy's text view. F2 is a bookmark key there; Studio has no
  // bookmarks in the text, so it keeps renaming.
  xmlspy: {
    renameElement: { key: "F2" },
    goToMatchingTag: { key: "Mod-Shift-\\" },
    goToDefinition: { key: "F12" },
    findReferences: { key: "Shift-F12" },
    toggleComment: { key: "Mod-/" },
    goToLine: { key: "Ctrl-g" },
    format: { key: "Shift-Alt-f" },
    check: { key: "F8" },
    run: { key: "F10" },
  },
};

const STORE = "urdr-studio.keymap";
let current: KeymapPreset = load();
const listeners = new Set<() => void>();

function load(): KeymapPreset {
  try {
    const v = localStorage.getItem(STORE);
    return v === "oxygen" || v === "xmlspy" ? v : "studio";
  } catch {
    return "studio";
  }
}

/** The preset chosen now. */
export function keymapPreset(): KeymapPreset {
  return current;
}

export function setKeymapPreset(p: KeymapPreset) {
  current = p;
  if (p === "studio") localStorage.removeItem(STORE);
  else localStorage.setItem(STORE, p);
  for (const l of listeners) l();
}

/** The preset, for React. */
export function useKeymapPreset(): KeymapPreset {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    keymapPreset,
  );
}

/** Extra keys a preset gives an action beyond its main one. */
const EXTRA: Record<KeymapPreset, Partial<Record<Action, Key[]>>> = {
  studio: {},
  oxygen: {},
  // F7 checks well-formedness in XMLSpy, F8 validates; Studio's check does both.
  xmlspy: { check: [{ key: "F7" }] },
};

/**
 * The preset keys of an editor, for the `actions` it has: each binding
 * runs only while its preset is chosen. Put it in the editor's
 * extensions; it takes precedence over the editor's own keys.
 */
export function presetKeys(actions: Partial<Record<Action, Command>>): Extension {
  const bindings: KeyBinding[] = [];
  for (const preset of PRESETS.map((p) => p.value)) {
    if (preset === "studio") continue;
    for (const [action, key] of Object.entries(KEYS[preset]) as [Action, Key][]) {
      const command = actions[action];
      if (!command) continue;
      for (const k of [key, ...(EXTRA[preset][action] ?? [])]) {
        bindings.push({ key: k.key, mac: k.mac, preventDefault: true, run: (view) => current === preset && command(view) });
      }
    }
  }
  // Studio's preset adds keys of its own only for actions the editors do
  // not bind themselves.
  for (const action of ["renameElement", "goToMatchingTag", "goToDefinition", "findReferences"] as const) {
    const command = actions[action];
    const key = KEYS.studio[action];
    if (command && key) bindings.push({ key: key.key, mac: key.mac, run: (view) => current === "studio" && command(view) });
  }
  return Prec.high(keymap.of(bindings));
}

const mac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);

/** A key as menus and help show it: "Ctrl+Shift+P", or "⇧⌘P" on a Mac. */
export function keyLabel(k: Key): string {
  const parts = (mac && k.mac ? k.mac : k.key).split(/-(?!$)/);
  const last = parts.pop()!;
  const name = last.startsWith("Arrow") ? { ArrowUp: "↑", ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→" }[last]! : last.length === 1 ? last.toUpperCase() : last;
  if (mac) {
    const sym: Record<string, string> = { Ctrl: "⌃", Alt: "⌥", Shift: "⇧", Mod: "⌘", Meta: "⌘" };
    // In the order a Mac lists them.
    const order = ["Ctrl", "Alt", "Shift", "Mod", "Meta"];
    return parts.sort((a, b) => order.indexOf(a) - order.indexOf(b)).map((p) => sym[p] ?? p).join("") + name;
  }
  const word: Record<string, string> = { Mod: "Ctrl", Meta: "Win" };
  const order = ["Mod", "Ctrl", "Alt", "Shift"];
  return [...parts.sort((a, b) => order.indexOf(a) - order.indexOf(b)).map((p) => word[p] ?? p), name].join("+");
}

/** The key the chosen preset puts `action` on, as menus show it; undefined when none. */
export function actionKey(action: Action, preset: KeymapPreset = current): string | undefined {
  const k = KEYS[preset][action];
  return k && keyLabel(k);
}
