// What Studio can make, picked the same way wherever something new is
// made: a project's New file, the tab bar's + and Browse's New document
// (lib/projects.ts `NEW_KINDS`). XQuery, XPath, XML and XSLT sit side by
// side; Schema opens a second row with the schema languages.
import { useState } from "react";
import { NEW_KINDS, newKindOf, type FileKind, type NewKind } from "../lib/projects";
import { Icon } from "./Icon";

const MAIN = NEW_KINDS.filter((k) => !k.schema);
const SCHEMAS = NEW_KINDS.filter((k) => k.schema);

export function kindInfo(kind: NewKind) {
  return NEW_KINDS.find((k) => k.value === kind)!;
}

/** The icon of a kind of file. */
export function iconFor(kind: FileKind) {
  return kind === "xslt" ? ("transform" as const) : kind === "xml" ? ("xml" as const) : ("query" as const);
}

/** The icon of a kind Studio can make: a schema is a document with the
 * check badge, the mark of a document checked against one. */
export function KindIcon({ kind, size = 14 }: { kind: NewKind; size?: number }) {
  const k = kindInfo(kind);
  return k.schema ? <Icon name="xml" badge="check" size={size} /> : <Icon name={iconFor(k.file)} size={size} />;
}

/** A new file's name and kind. A name without an extension gets the
 * kind's; typing an extension picks its kind, and picking a kind changes
 * a typed extension. */
export function useNewName(initial: NewKind = "xquery") {
  const [name, setName] = useState("");
  const [kind, setKind] = useState<NewKind>(initial);
  const n = name.trim();
  const full = n && !n.includes(".") ? `${n}.${kindInfo(kind).ext}` : n;
  return {
    name,
    kind,
    full,
    type(value: string) {
      setName(value);
      const k = value.lastIndexOf(".") > 0 ? newKindOf(value) : undefined;
      if (k) setKind(k);
    },
    pick(k: NewKind) {
      setKind(k);
      const dot = n.lastIndexOf(".");
      if (dot > 0 && newKindOf(n) !== k) setName(`${n.slice(0, dot)}.${kindInfo(k).ext}`);
    },
  };
}

export type NewName = ReturnType<typeof useNewName>;

/** The name field and the kinds right under it, without a label of their
 * own: the choices say what they are. */
export function NameAndKind({ state, label = "Name" }: { state: NewName; label?: string }) {
  const schema = kindInfo(state.kind).schema;
  return (
    <>
      <label className="field">
        <span>{label}</span>
        <input
          className="input"
          value={state.name}
          onChange={(e) => state.type(e.target.value)}
          required
          autoFocus
          spellCheck={false}
          autoCapitalize="off"
        />
      </label>
      <div className="field kind-field">
        <div className="segmented wide" role="radiogroup" aria-label="Kind">
          {MAIN.map((k) => (
            <button
              key={k.value}
              type="button"
              role="radio"
              aria-checked={state.kind === k.value}
              title={`${k.long}, saved as .${k.ext}`}
              onClick={() => state.pick(k.value)}
            >
              <Icon name={iconFor(k.file)} size={14} />
              {k.label}
            </button>
          ))}
          <button
            type="button"
            role="radio"
            aria-checked={!!schema}
            title="A schema to check documents against: RELAX NG, Schematron or XML Schema"
            onClick={() => !schema && state.pick("rng")}
          >
            <KindIcon kind="rng" />
            Schema
          </button>
        </div>
        {schema && (
          <div className="segmented wide sub" role="radiogroup" aria-label="Schema language">
            {SCHEMAS.map((k) => (
              <button
                key={k.value}
                type="button"
                role="radio"
                aria-checked={state.kind === k.value}
                title={`${k.long}, saved as .${k.ext}`}
                onClick={() => state.pick(k.value)}
              >
                {k.label}
              </button>
            ))}
          </div>
        )}
      </div>
    </>
  );
}
