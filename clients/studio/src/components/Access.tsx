// The parts the Settings page draws access with (spec/protocol §4b): a
// person's initials, a level as three steps, a None / Read / Write / Manage
// picker, an on/off switch, and the access table of a user or role.
import type { Grant } from "@urdr/client";
import { LEVEL_NAME, SERVER_PRIVILEGE_TEXT, SERVER_PRIVILEGES, sourceText, type Level, type ServerPrivilege } from "../lib/access";
import { SERVER_COLOURS } from "../lib/servers";
import { Icon } from "./Icon";

/** Up to two letters for an avatar: `haller` → HA, `anna.berg` → AB. */
export function initials(name: string): string {
  const parts = name.split(/[._@-]+/).filter(Boolean);
  const letters = parts.length > 1 ? `${parts[0]!.charAt(0)}${parts[1]!.charAt(0)}` : name.slice(0, 2);
  return letters.toUpperCase();
}

/** A colour for a name, the same each time: one of the server colours. */
export function nameColour(name: string): string {
  let h = 0;
  for (const c of name) h = (h * 31 + c.codePointAt(0)!) >>> 0;
  return SERVER_COLOURS[h % SERVER_COLOURS.length]!.value;
}

/** A person's initials on a colour of their own. */
export function Avatar({ name, size = 26, color }: { name: string; size?: number; color?: string }) {
  return (
    <span
      className="person-avatar"
      aria-hidden="true"
      style={{ width: size, height: size, borderRadius: size / 2, fontSize: Math.round(size * 0.38), background: color ?? nameColour(name) }}
    >
      {initials(name)}
    </span>
  );
}

/** A level as three steps, read, write and manage, with its name. */
export function LevelMeter({ level }: { level: Level }) {
  return (
    <span className="level" data-level={level} title={LEVEL_NAME[level]}>
      <span className="steps" aria-hidden="true">
        <span />
        <span />
        <span />
      </span>
      <span className="level-name">{LEVEL_NAME[level]}</span>
    </span>
  );
}

/**
 * Picks a level. Steps up to `inherited` are shaded: a role already gives
 * them, so an own grant adds only above them.
 */
export function LevelPicker({
  label,
  value,
  inherited = 0,
  disabled = false,
  onChange,
}: {
  label: string;
  value: Level;
  inherited?: Level;
  disabled?: boolean;
  onChange(l: Level): void;
}) {
  return (
    <span className="seg" role="radiogroup" aria-label={label}>
      {LEVEL_NAME.map((name, i) => (
        <button
          key={name}
          type="button"
          role="radio"
          className="seg-opt"
          aria-checked={i === value}
          data-inherited={i > 0 && i <= inherited ? "true" : undefined}
          disabled={disabled}
          onClick={() => i !== value && onChange(i as Level)}
        >
          {name}
        </button>
      ))}
    </span>
  );
}

/** An on/off switch with an accessible name. */
export function Switch({ label, checked, disabled = false, onChange }: { label: string; checked: boolean; disabled?: boolean; onChange(on: boolean): void }) {
  return (
    <button type="button" role="switch" className="switch" aria-label={label} aria-checked={checked} disabled={disabled} onClick={() => onChange(!checked)} />
  );
}

const RANK: Record<string, Level> = { read: 1, write: 2, manage: 3 };

/** A scope: a whole database (`path` empty) or a collection in it. */
export interface Scope {
  database: string;
  path: string;
}

const scopeOf = (g: Grant): Scope | undefined =>
  "database" in g ? { database: g.database, path: g.collection?.replace(/^\/+|\/+$/g, "") ?? "" } : undefined;

/** The highest level `grants` give on exactly `scope`. */
export function levelOn(grants: Grant[], scope: Scope): Level {
  let level: Level = 0;
  for (const g of grants) {
    const s = scopeOf(g);
    if (s && s.database === scope.database && s.path === scope.path) level = Math.max(level, RANK[g.privilege] ?? 0) as Level;
  }
  return level;
}

/** The grants to revoke and the one to grant so that `grants` give exactly `level` on `scope`. */
export function levelChange(grants: Grant[], scope: Scope, level: Level): { revoke: Grant[]; grant?: Grant } {
  const revoke = grants.filter((g) => {
    const s = scopeOf(g);
    return s && s.database === scope.database && s.path === scope.path && RANK[g.privilege] !== level;
  });
  const has = grants.some((g) => {
    const s = scopeOf(g);
    return s && s.database === scope.database && s.path === scope.path && RANK[g.privilege] === level;
  });
  const privilege = (["read", "write", "manage"] as const)[level - 1];
  const grant: Grant | undefined =
    level > 0 && !has && privilege ? { privilege, database: scope.database, ...(scope.path ? { collection: scope.path } : {}) } : undefined;
  return { revoke, grant };
}

/** A role's grants with its name, for a user's table. */
export interface RoleGrants {
  role: string;
  grants: Grant[];
}

/**
 * The access table of a user or role: a row per database, and per
 * collection that has a grant, with the holder's own level to pick, what
 * their roles already give, and the result.
 */
export function AccessTable({
  holder,
  databases,
  own,
  roles = [],
  busy = false,
  onLevel,
  onCollection,
}: {
  /** "haller" or "role editors", for the controls' names. */
  holder: string;
  databases: string[];
  own: Grant[];
  /** For a user, the grants of each of their roles. */
  roles?: RoleGrants[];
  busy?: boolean;
  onLevel(scope: Scope, level: Level): void;
  onCollection(): void;
}) {
  const scopes: Scope[] = databases.map((database) => ({ database, path: "" }));
  for (const g of [...own, ...roles.flatMap((r) => r.grants)]) {
    const s = scopeOf(g);
    if (s && !scopes.some((o) => o.database === s.database && o.path === s.path)) scopes.push(s);
  }
  scopes.sort((a, b) => a.database.localeCompare(b.database) || a.path.localeCompare(b.path));
  const withRoles = roles.length > 0;
  return (
    <div className="settings-card access" role="list" aria-label={`Databases of ${holder}`}>
      <div className={withRoles ? "access-head" : "access-head two"} aria-hidden="true">
        <span>Database</span>
        <span>{withRoles ? "Own grant" : "Level"}</span>
        {withRoles && <span>Result</span>}
      </div>
      {scopes.map((s) => {
        const mine = levelOn(own, s);
        // A role's grant on the whole database covers its collections too.
        const given = roles
          .map((r) => ({ role: r.role, level: Math.max(levelOn(r.grants, s), s.path ? levelOn(r.grants, { database: s.database, path: "" }) : 0) as Level }))
          .filter((r) => r.level > 0);
        const inherited = given.reduce<Level>((m, r) => (r.level > m ? r.level : m), 0);
        const via = given.filter((r) => r.level === inherited).map((r) => r.role);
        const name = s.path ? `${s.database}/${s.path}` : s.database;
        return (
          <div key={name} className={`${withRoles ? "access-row" : "access-row two"}${s.path ? " coll" : ""}`} role="listitem">
            <span className="db">
              <Icon name={s.path ? "folder" : "db"} size={15} />
              <span className="text">
                <span className={s.path ? "title mono" : "title"}>{name}</span>
                {withRoles && <span className="via">{inherited ? `${LEVEL_NAME[inherited]} through ${sourceText(via)}` : "no role"}</span>}
              </span>
            </span>
            <LevelPicker label={`Level of ${holder} on ${name}`} value={mine} inherited={inherited} disabled={busy} onChange={(l) => onLevel(s, l)} />
            {withRoles && <LevelMeter level={Math.max(mine, inherited) as Level} />}
          </div>
        );
      })}
      {scopes.length === 0 && <div className="settings-row faint">No database yet.</div>}
      <div className="access-foot">
        <button type="button" className="btn ghost small" onClick={onCollection}>
          <Icon name="folder" badge="plus" size={14} />
          Grant on a collection…
        </button>
        {withRoles && <span className="hint">Green steps come from roles. An own grant can only add to them.</span>}
      </div>
    </div>
  );
}

/** The server-wide rights of a user or role, as switches of its own grants. */
export function ServerRights({
  holder,
  own,
  roles = [],
  busy = false,
  onChange,
}: {
  holder: string;
  own: Grant[];
  roles?: RoleGrants[];
  busy?: boolean;
  onChange(privilege: ServerPrivilege, on: boolean): void;
}) {
  return (
    <div className="settings-card" role="list" aria-label={`Server rights of ${holder}`}>
      {SERVER_PRIVILEGES.map((p) => {
        const on = own.some((g) => g.privilege === p);
        const via = roles.filter((r) => r.grants.some((g) => g.privilege === p)).map((r) => r.role);
        return (
          <div key={p} className="settings-row" role="listitem">
            <Icon name="server" size={16} />
            <span className="text">
              <span className="title">{SERVER_PRIVILEGE_TEXT[p].title}</span>
              <span className="detail">
                {SERVER_PRIVILEGE_TEXT[p].detail}
                {via.length > 0 && ` · also ${sourceText(via)}`}
              </span>
            </span>
            <Switch label={`${SERVER_PRIVILEGE_TEXT[p].title} for ${holder}`} checked={on} disabled={busy} onChange={(v) => onChange(p, v)} />
          </div>
        );
      })}
    </div>
  );
}
