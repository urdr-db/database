// The Settings page (work package ST-06): the user's own account and
// Studio's own preferences; users, roles and grants (spec/protocol §4b);
// backups (§4c); schema sites and downloaded schemas (§4d, decision
// `schema-sources`); indexes (§4a, in Indexes.tsx). Each section shows
// only the actions the user may take; the server still checks each one.
import { Fragment, useCallback, useEffect, useState } from "react";
import type { BackupInfo, Client, Grant, GrantHolder, Privileges, RoleInfo, SchemaState, ServerLogEntry, UserInfo } from "@urdr/client";
import { ConfirmDialog, FormDialog, NameDialog } from "../components/Dialog";
import { FieldRow } from "../components/Form";
import { Icon } from "../components/Icon";
import { PanelHead } from "../components/PanelHead";
import { Select } from "../components/Select";
import { Splitter } from "../components/Splitter";
import { accessFrom, LEVEL_NAME, SERVER_PRIVILEGE_TEXT, SERVER_PRIVILEGES, sourceText, type Level, type Sourced } from "../lib/access";
import { EXPLORER, explorerName, useStoredSize } from "../lib/layout";
import type { Permissions } from "../lib/perms";
import { forgetServer, loadServers, recolourServer, SERVER_COLOURS, type SavedServer } from "../lib/servers";
import { hasKeptSession, type Session } from "../lib/session";
import { clearHistory, loadHistory, onHistory } from "../lib/storage";
import type { ThemeChoice } from "../lib/theme";
import { formatSize } from "./Browse";
import { Indexes } from "./Indexes";

type Section = "account" | "studio" | "users" | "roles" | "backups" | "schemas" | "indexes";

/** The sections, in two groups: what is the user's own, and the server's. */
const SECTIONS: { id: Section; label: string; icon: "user" | "monitor" | "users" | "shield" | "backup" | "globe" | "index"; group?: string }[] = [
  { id: "account", label: "My account", icon: "user", group: "You" },
  { id: "studio", label: "Studio", icon: "monitor" },
  { id: "users", label: "Users", icon: "users", group: "Server" },
  { id: "roles", label: "Roles", icon: "shield" },
  { id: "backups", label: "Backups", icon: "backup" },
  { id: "schemas", label: "Schema sites", icon: "globe" },
  { id: "indexes", label: "Indexes", icon: "index" },
];

const SCOPED = ["read", "write", "manage"] as const;
const SERVER = ["create-database", "manage-users", "files", "network", "processes"] as const;
type Privilege = (typeof SCOPED)[number] | (typeof SERVER)[number];

/** Clients should refuse shorter passwords (spec/protocol §4b). */
const MIN_PASSWORD = 8;

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
const formatDate = (d: Date) =>
  d.toLocaleString(undefined, { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit" });

/** A grant as people read it: `write on letters/1750`, `create-database`. */
export function grantLabel(g: Grant): string {
  if (!("database" in g)) return g.privilege;
  return `${g.privilege} on ${[g.database, g.collection].filter(Boolean).join("/")}`;
}

type Modal =
  | { kind: "new-user" }
  | { kind: "new-role" }
  | { kind: "password"; user: string; own: boolean }
  | { kind: "grant"; holder: GrantHolder }
  | { kind: "drop-user"; name: string }
  | { kind: "drop-role"; name: string }
  | { kind: "backup" }
  | { kind: "restore"; backup: BackupInfo }
  | { kind: "delete-backup"; backup: BackupInfo }
  | { kind: "add-site" }
  | { kind: "remove-site"; site: string }
  | { kind: "forget-schema"; url: string }
  | undefined;

export interface AdminProps {
  client: Client;
  session: Pick<Session, "address" | "name" | "color">;
  perms: Permissions;
  theme: ThemeChoice;
  onTheme(t: ThemeChoice): void;
  /** After a change that may change the user's own permissions. */
  onChanged(): void;
  onLogOut(): void;
}

/** The user's own sign-ins from the server log, and how long it reaches back. */
interface SignIns {
  entries: ServerLogEntry[];
  /** Since when the server has been running, if it says. */
  since?: Date;
}

/** Sign-ins shown on My account. */
const SIGN_INS = 5;

export function Admin({ client, session, perms, theme, onTheme, onChanged, onLogOut }: AdminProps) {
  const manager = perms.canManageUsers();
  // Restoring and deleting backups need the admin role (decision `database-backup`).
  const admin = perms.isAdmin();
  const [section, setSection] = useState<Section>("account");
  const [modal, setModal] = useState<Modal>();
  const [notice, setNotice] = useState<{ kind: "ok" | "error"; text: string }>();
  const [me, setMe] = useState<Privileges>();
  const [sources, setSources] = useState<Sourced[]>();
  const [signIns, setSignIns] = useState<SignIns>();
  const [users, setUsers] = useState<UserInfo[]>();
  const [roles, setRoles] = useState<RoleInfo[]>();
  const [backups, setBackups] = useState<BackupInfo[]>();
  const [schemas, setSchemas] = useState<SchemaState>();
  const [databases, setDatabases] = useState<string[]>([]);
  const [selected, setSelected] = useState<string>();
  const [error, setError] = useState<string>();

  const load = useCallback(async () => {
    setError(undefined);
    try {
      if (section === "account") {
        const [p, d] = await Promise.all([client.showPrivileges(), client.listDatabases()]);
        setMe(p);
        setDatabases(d);
        setSources(manager ? await grantSources(client, p.user).catch(() => undefined) : undefined);
        setSignIns(admin ? await ownSignIns(client, p.user).catch(() => undefined) : undefined);
      }
      if (section === "users" || section === "roles") {
        const [u, r, d] = await Promise.all([client.listUsers(), client.listRoles(), client.listDatabases()]);
        setUsers(u);
        setRoles(r);
        setDatabases(d);
      }
      if (section === "backups") {
        const [b, d] = await Promise.all([client.listBackups(), client.listDatabases()]);
        setBackups(b);
        setDatabases(d);
      }
      if (section === "schemas") setSchemas(await client.listSchemas());
    } catch (e) {
      setError(message(e));
    }
  }, [client, section, manager, admin]);

  useEffect(() => {
    void load();
  }, [load]);

  const go = (s: Section) => {
    setSection(s);
    setSelected(undefined);
    setNotice(undefined);
  };

  /** Runs a change, then reloads the section and the user's permissions. */
  const change = async (run: () => Promise<unknown>, done?: string) => {
    setNotice(undefined);
    try {
      await run();
      if (done) setNotice({ kind: "ok", text: done });
    } catch (e) {
      setNotice({ kind: "error", text: message(e) });
    }
    await load();
    onChanged();
  };

  const [explorerWidth, setExplorerWidth] = useStoredSize(explorerName("admin"), EXPLORER, "explorer");
  // Schema sites are the administrators' to change, so only they see them.
  const visible = SECTIONS.filter(
    (s) => (manager || (s.id !== "users" && s.id !== "roles")) && (admin || s.id !== "schemas"),
  );
  const user = section === "users" ? users?.find((u) => u.name === selected) : undefined;
  const role = section === "roles" ? roles?.find((r) => r.name === selected) : undefined;

  return (
    <>
      <aside className="panel explorer" aria-label="Settings" style={{ flexBasis: explorerWidth }}>
        <PanelHead label="Settings" />
        <nav aria-label="Settings sections" style={{ display: "flex", flexDirection: "column", gap: 1 }}>
          {visible.map((s) => (
            <Fragment key={s.id}>
              {s.group && (
                <div className="nav-group" aria-hidden="true">
                  {s.group}
                </div>
              )}
              <button type="button" className="row" aria-current={section === s.id ? "true" : undefined} onClick={() => go(s.id)}>
                <Icon name={s.icon} size={15} />
                <span className="name">{s.label}</span>
              </button>
            </Fragment>
          ))}
        </nav>
      </aside>
      <Splitter axis="x" label="Resize the sections" value={explorerWidth} size={EXPLORER} onChange={setExplorerWidth} />
      {section === "indexes" && <Indexes client={client} perms={perms} />}
      {(section === "account" || section === "studio") && (
        <main className="browse">
          <section className="panel settings-page" aria-label={SECTIONS.find((s) => s.id === section)?.label}>
            {notice && (
              <div className={`notice ${notice.kind} inline`} role={notice.kind === "error" ? "alert" : "status"}>
                {notice.text}
              </div>
            )}
            {error && (
              <div className="notice error inline" role="alert">
                {error}
              </div>
            )}
            {section === "account" && me && (
              <Account
                me={me}
                session={session}
                sources={sources}
                databases={databases}
                signIns={signIns}
                kept={hasKeptSession()}
                onPassword={() => setModal({ kind: "password", user: me.user, own: true })}
                onLogOut={onLogOut}
              />
            )}
            {section === "studio" && <StudioPreferences theme={theme} onTheme={onTheme} current={session} />}
          </section>
        </main>
      )}
      {section !== "indexes" && section !== "account" && section !== "studio" && (
        <main className="browse">
          <section className="panel listing" aria-label={SECTIONS.find((s) => s.id === section)?.label}>
            <div className="listing-head">
              <h1 className="section-title">{SECTIONS.find((s) => s.id === section)?.label}</h1>
              <span className="actions">
                {section === "users" && (
                  <button type="button" className="btn primary" onClick={() => setModal({ kind: "new-user" })}>
                    <Icon name="user" badge="plus" size={14} />
                    New user
                  </button>
                )}
                {section === "roles" && (
                  <button type="button" className="btn primary" onClick={() => setModal({ kind: "new-role" })}>
                    <Icon name="shield" badge="plus" size={14} />
                    New role
                  </button>
                )}
                {section === "schemas" && admin && (
                  <>
                    {schemas && schemas.copies.length > 0 && (
                      <button
                        type="button"
                        className="btn"
                        onClick={() => change(() => client.refreshSchemas(), "Downloaded every schema again.")}
                      >
                        <Icon name="refresh" size={14} />
                        Refresh all
                      </button>
                    )}
                    <button type="button" className="btn primary" onClick={() => setModal({ kind: "add-site" })}>
                      <Icon name="globe" badge="plus" size={14} />
                      Add site
                    </button>
                  </>
                )}
                {section === "backups" && databases.some((d) => perms.canManage(d)) && (
                  <button type="button" className="btn primary" onClick={() => setModal({ kind: "backup" })}>
                    <Icon name="backup" size={14} />
                    Back up a database
                  </button>
                )}
              </span>
            </div>
            {notice && (
              <div className={`notice ${notice.kind} inline`} role={notice.kind === "error" ? "alert" : "status"}>
                {notice.text}
              </div>
            )}
            {error && (
              <div className="notice error inline" role="alert">
                {error}
              </div>
            )}
            {section === "users" && users && (
              <div className="table-wrap">
                <table className="table">
                  <thead>
                    <tr>
                      <th>User</th>
                      <th>Roles</th>
                      <th>Own grants</th>
                    </tr>
                  </thead>
                  <tbody>
                    {users.map((u) => (
                      <tr key={u.name} className="clickable" aria-selected={selected === u.name} onClick={() => setSelected(u.name)}>
                        <td>
                          <button type="button" className="cell-name">
                            <Icon name="user" size={15} />
                            <span>{u.name}</span>
                          </button>
                        </td>
                        <td>{u.roles.join(", ") || "—"}</td>
                        <td>{u.grants.length || "—"}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
            {section === "roles" && roles && (
              <div className="table-wrap">
                <table className="table">
                  <thead>
                    <tr>
                      <th>Role</th>
                      <th>Members</th>
                      <th>Grants</th>
                    </tr>
                  </thead>
                  <tbody>
                    {roles.map((r) => (
                      <tr key={r.name} className="clickable" aria-selected={selected === r.name} onClick={() => setSelected(r.name)}>
                        <td>
                          <button type="button" className="cell-name">
                            <Icon name="shield" size={15} />
                            <span>{r.name}</span>
                          </button>
                        </td>
                        <td>{users?.filter((u) => u.roles.includes(r.name)).length || "—"}</td>
                        <td>{r.grants.length || "—"}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
                {roles.length === 0 && <div className="placeholder">No roles yet. The built-in admin role is not listed.</div>}
              </div>
            )}
            {section === "backups" && backups && (
              <div className="table-wrap">
                <table className="table">
                  <thead>
                    <tr>
                      <th>Database</th>
                      <th>Taken</th>
                      <th className="num">Records</th>
                      <th className="num">Size</th>
                      {admin && <th aria-label="Actions" />}
                    </tr>
                  </thead>
                  <tbody>
                    {backups.map((b) => (
                      <tr key={`${b.database}/${b.id}`} title={`Backup ${b.id}`}>
                        <td>
                          <span className="cell-name">
                            <Icon name="db" size={15} />
                            <span>{b.database}</span>
                          </span>
                        </td>
                        <td>{formatDate(b.created)}</td>
                        <td className="num">{b.records.toLocaleString()}</td>
                        <td className="num">{formatSize(b.bytes)}</td>
                        {admin && (
                          <td>
                            <span className="row-actions">
                            <button type="button" className="btn compact" onClick={() => setModal({ kind: "restore", backup: b })}>
                              Restore
                            </button>
                            <button
                              type="button"
                              className="btn ghost icon tiny"
                              aria-label={`Delete backup ${b.id} of ${b.database}`}
                              title="Delete backup"
                              onClick={() => setModal({ kind: "delete-backup", backup: b })}
                            >
                              <Icon name="trash" size={14} />
                            </button>
                            </span>
                          </td>
                        )}
                      </tr>
                    ))}
                  </tbody>
                </table>
                {backups.length === 0 && (
                  <div className="placeholder">{admin ? "No backups yet." : "No backups of the databases you manage."}</div>
                )}
              </div>
            )}
            {section === "schemas" && schemas && (
              <SchemaSites
                state={schemas}
                admin={admin}
                onRemoveSite={(site) => setModal({ kind: "remove-site", site })}
                onRefresh={(url) => change(() => client.refreshSchemas([url]), `Downloaded ${url} again.`)}
                onForget={(url) => setModal({ kind: "forget-schema", url })}
              />
            )}
          </section>
          {user && (
            <Holder
              key={`user:${user.name}`}
              kind="user"
              name={user.name}
              builtIn={user.name === "admin"}
              roles={user.roles}
              allRoles={roles?.map((r) => r.name) ?? []}
              grants={user.grants}
              onAddRole={(r) => change(() => client.addRole(user.name, r))}
              onRemoveRole={(r) => change(() => client.removeRole(user.name, r))}
              onRevoke={(g) => change(() => client.revoke({ user: user.name }, g))}
              onGrant={() => setModal({ kind: "grant", holder: { user: user.name } })}
              onPassword={() => setModal({ kind: "password", user: user.name, own: false })}
              onDrop={() => setModal({ kind: "drop-user", name: user.name })}
            />
          )}
          {role && (
            <Holder
              key={`role:${role.name}`}
              kind="role"
              name={role.name}
              builtIn={false}
              roles={users?.filter((u) => u.roles.includes(role.name)).map((u) => u.name) ?? []}
              grants={role.grants}
              onRevoke={(g) => change(() => client.revoke({ role: role.name }, g))}
              onGrant={() => setModal({ kind: "grant", holder: { role: role.name } })}
              onDrop={() => setModal({ kind: "drop-role", name: role.name })}
            />
          )}
        </main>
      )}
      {modal?.kind === "new-user" && (
        <PasswordDialog
          title="New user"
          action="Create"
          withName
          onClose={() => setModal(undefined)}
          onSubmit={async (name, password) => {
            await client.createUser(name, password);
            setSelected(name);
            await load();
          }}
        />
      )}
      {modal?.kind === "password" && (
        <PasswordDialog
          title={modal.own ? "Change your password" : `Set the password of ${modal.user}`}
          action="Set password"
          onClose={() => setModal(undefined)}
          onSubmit={async (_, password) => {
            await client.setPassword(modal.user, password);
            setNotice({ kind: "ok", text: modal.own ? "Your password is changed." : `The password of ${modal.user} is changed.` });
          }}
        />
      )}
      {modal?.kind === "new-role" && (
        <NameDialog
          title="New role"
          label="Name"
          action="Create"
          onClose={() => setModal(undefined)}
          onSubmit={async (name) => {
            await client.createRole(name);
            setSelected(name);
            await load();
          }}
        />
      )}
      {modal?.kind === "grant" && (
        <GrantDialog
          holder={modal.holder}
          databases={databases}
          onClose={() => setModal(undefined)}
          onSubmit={async (g) => {
            await client.grant(modal.holder, g);
            await load();
            onChanged();
          }}
        />
      )}
      {modal?.kind === "drop-user" && (
        <ConfirmDialog
          title="Drop user"
          action="Drop"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await client.dropUser(modal.name);
            setSelected(undefined);
            await load();
          }}
        >
          Drop user <b>{modal.name}</b>? They can no longer log in, and their own grants are removed.
        </ConfirmDialog>
      )}
      {modal?.kind === "drop-role" && (
        <ConfirmDialog
          title="Drop role"
          action="Drop"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await client.dropRole(modal.name);
            setSelected(undefined);
            await load();
            onChanged();
          }}
        >
          Drop role <b>{modal.name}</b>? Its members lose the grants it gave them.
        </ConfirmDialog>
      )}
      {modal?.kind === "backup" && (
        <BackupDialog
          databases={databases.filter((d) => perms.canManage(d))}
          onClose={() => setModal(undefined)}
          onSubmit={async (d) => {
            const b = await client.backupDatabase(d);
            setNotice({ kind: "ok", text: `Backed up ${d}: ${b.records.toLocaleString()} records, ${formatSize(b.bytes)}.` });
            await load();
          }}
        />
      )}
      {modal?.kind === "add-site" && (
        <NameDialog
          title="Add a schema site"
          label="Site, such as tei-c.org or *.example.org"
          action="Add"
          onClose={() => setModal(undefined)}
          onSubmit={async (site) => {
            setSchemas(await client.addSchemaSite(site.trim()));
            setNotice({ kind: "ok", text: `Schemas may now be downloaded from ${site.trim()}.` });
          }}
        />
      )}
      {modal?.kind === "remove-site" && (
        <ConfirmDialog
          title="Remove schema site"
          action="Remove"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            setSchemas(await client.removeSchemaSite(modal.site));
          }}
        >
          Remove <b>{modal.site}</b>? Documents whose schemas are there can no longer be checked. Copies already
          downloaded from it are kept but not used.
        </ConfirmDialog>
      )}
      {modal?.kind === "forget-schema" && (
        <ConfirmDialog
          title="Remove downloaded schema"
          action="Remove"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            setSchemas(await client.forgetSchemas([modal.url]));
          }}
        >
          Remove the server's copy of <b>{modal.url}</b>? The next check that needs it downloads it again.
        </ConfirmDialog>
      )}
      {modal?.kind === "restore" && (
        <NameDialog
          title={`Restore a backup of ${modal.backup.database}`}
          label="New database name"
          action="Restore"
          initial={`${modal.backup.database}-restored`}
          onClose={() => setModal(undefined)}
          onSubmit={async (name) => {
            await client.restoreDatabase(modal.backup.database, modal.backup.id, name);
            setNotice({ kind: "ok", text: `Restored ${modal.backup.database} as ${name}.` });
            await load();
            onChanged();
          }}
        />
      )}
      {modal?.kind === "delete-backup" && (
        <ConfirmDialog
          title="Delete backup"
          action="Delete"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            await client.deleteBackup(modal.backup.database, modal.backup.id);
            await load();
          }}
        >
          Delete the backup of <b>{modal.backup.database}</b> taken {formatDate(modal.backup.created)}? It cannot be restored afterwards.
        </ConfirmDialog>
      )}
    </>
  );
}

/** The logged-in user: who they are, what they may do, and how they are signed in. */
function Account({
  me,
  session,
  sources,
  databases,
  signIns,
  kept,
  onPassword,
  onLogOut,
}: {
  me: Privileges;
  session: Pick<Session, "address" | "name" | "color">;
  /** Where each grant comes from, when the user may list users and roles. */
  sources?: Sourced[];
  /** Every database on the server, or `undefined` while unknown. */
  databases?: string[];
  /** For administrators, their sign-ins from the server log. */
  signIns?: SignIns;
  /** This tab logs in again after a reload. */
  kept: boolean;
  onPassword(): void;
  onLogOut(): void;
}) {
  const admin = me.roles.includes("admin");
  const access = accessFrom(sources ?? me.grants.map((grant) => ({ grant })));
  const known = sources !== undefined;
  const others = databases ? databases.filter((d) => !access.databases.some((a) => a.database === d)).length : 0;
  return (
    <div className="settings">
      <header className="profile">
        <span className="avatar large" style={{ background: session.color }} aria-hidden="true">
          {initials(me.user)}
        </span>
        <div className="who">
          <h2 className="name">{me.user}</h2>
          <span className="where">
            <span className="server-dot" style={{ background: session.color }} aria-hidden="true" />
            {session.address}
            {session.name !== session.address && <span className="faint"> · {session.name}</span>}
          </span>
        </div>
        <span className="chips" aria-label="Roles">
          {admin && <span className="chip accent">Administrator</span>}
          {me.roles
            .filter((r) => r !== "admin")
            .map((r) => (
              <span key={r} className="chip">
                <Icon name="shield" size={12} />
                {r}
              </span>
            ))}
        </span>
      </header>

      <section className="settings-group" aria-labelledby="account-access">
        <h2 id="account-access" className="settings-label">
          What you can do
        </h2>
        {admin ? (
          <div className="settings-card">
            <div className="settings-row">
              <Icon name="star" size={16} />
              <span className="text">
                <span className="title">Everything</span>
                <span className="detail">The admin role allows every action on every database, and reading the server log.</span>
              </span>
            </div>
          </div>
        ) : (
          <>
            <div className="settings-card" role="list" aria-label="Databases">
              {access.databases.map((d) => (
                <div key={d.database} role="listitem" className="settings-row-group">
                  <div className="settings-row">
                    <Icon name="db" size={16} />
                    <span className="text">
                      <span className="title">{d.database}</span>
                      {known && d.from.length > 0 && <span className="detail">through {sourceText(d.from, "your own grant")}</span>}
                    </span>
                    <LevelMeter level={d.level} />
                  </div>
                  {d.collections.map((c) => (
                    <div key={c.path} className="settings-row sub">
                      <Icon name="folder" size={15} />
                      <span className="text">
                        <span className="title mono">{c.path}</span>
                        {known && <span className="detail">through {sourceText(c.from, "your own grant")}</span>}
                      </span>
                      <LevelMeter level={c.level} />
                    </div>
                  ))}
                </div>
              ))}
              {access.databases.length === 0 && (
                <div className="settings-row">
                  <Icon name="db" size={16} />
                  <span className="text">
                    <span className="title">No database yet</span>
                    <span className="detail">Ask an administrator for a grant, or create a database if you may.</span>
                  </span>
                </div>
              )}
            </div>
            <div className="settings-card" role="list" aria-label="On the server">
              {SERVER_PRIVILEGES.map((p) => {
                const from = access.server.get(p);
                return (
                  <div key={p} className={from ? "settings-row" : "settings-row off"} role="listitem">
                    <Icon name={from ? "check" : "x"} size={16} />
                    <span className="text">
                      <span className={from ? "title" : "title faint"}>{SERVER_PRIVILEGE_TEXT[p].title}</span>
                      <span className="detail">
                        {SERVER_PRIVILEGE_TEXT[p].detail}
                        {from && known && ` · through ${sourceText(from, "your own grant")}`}
                      </span>
                    </span>
                    <span className={from ? "value" : "value faint"}>{from ? "Allowed" : "Not allowed"}</span>
                  </div>
                );
              })}
            </div>
            {others > 0 && (
              <p className="settings-foot">
                {others === 1 ? "One other database is" : `${others} other databases are`} on this server, which you cannot open.
              </p>
            )}
          </>
        )}
      </section>

      <section className="settings-group" aria-labelledby="account-security">
        <h2 id="account-security" className="settings-label">
          Sign-in and security
        </h2>
        <div className="settings-card">
          <div className="settings-row">
            <Icon name="key" size={16} />
            <span className="text">
              <span className="title">Password</span>
              <span className="detail">Changing it ends every remembered login of yours, in other tabs too.</span>
            </span>
            <button type="button" className="btn small" onClick={onPassword}>
              Change password…
            </button>
          </div>
          <div className="settings-row">
            <Icon name="monitor" size={16} />
            <span className="text">
              <span className="title">This tab</span>
              <span className="detail">
                {kept
                  ? "Stays signed in when the page reloads, until you close the tab or log out. The password is never kept."
                  : "Asks for your password again when the page reloads."}
              </span>
            </span>
            <button type="button" className="btn small" onClick={onLogOut}>
              <Icon name="logout" size={14} />
              Log out
            </button>
          </div>
        </div>
      </section>

      {signIns && (
        <section className="settings-group" aria-labelledby="account-sign-ins">
          <h2 id="account-sign-ins" className="settings-label">
            Recent sign-ins{" "}
            <span className="hint">
              · {signIns.since ? `since the server started ${formatDate(signIns.since)}` : "since the server started"}
            </span>
          </h2>
          <div className="settings-card" role="list" aria-label="Recent sign-ins">
            {signIns.entries.map((e) => {
              const ok = e.outcome === "ok";
              return (
                <div key={e.id} className="settings-row" role="listitem">
                  <Icon name={ok ? "check" : "alert"} size={16} />
                  <span className="text">
                    <span className="title">{formatDate(e.started)}</span>
                    <span className="detail">
                      {[signInHow(e), e.address, e.transport === "http" ? "HTTP API" : ""].filter(Boolean).join(" · ")}
                    </span>
                  </span>
                  {!ok && <span className="value danger">{e.error ? "Refused" : "Failed"}</span>}
                </div>
              );
            })}
            {signIns.entries.length === 0 && (
              <div className="settings-row">
                <Icon name="history" size={16} />
                <span className="text">
                  <span className="detail">None since the server started.</span>
                </span>
              </div>
            )}
          </div>
        </section>
      )}
    </div>
  );
}

/** How a sign-in logged in, from the mechanism the log names. */
function signInHow(e: ServerLogEntry): string {
  if (/token/i.test(e.detail)) return "Remembered login";
  return e.outcome === "ok" ? "Password" : "Wrong password or name";
}

/**
 * Each grant that applies to `user`, with the role it comes from. Needs
 * `MANAGE_USERS`; the built-in admin role is not listed and gives no grants.
 */
async function grantSources(client: Client, user: string): Promise<Sourced[]> {
  const [users, roles] = await Promise.all([client.listUsers(), client.listRoles()]);
  const me = users.find((u) => u.name === user);
  if (!me) return [];
  return [
    ...me.grants.map((grant) => ({ grant })),
    ...roles.filter((r) => me.roles.includes(r.name)).flatMap((r) => r.grants.map((grant) => ({ grant, role: r.name }))),
  ];
}

/** The newest sign-ins of `user` in the server log, which only administrators may read. */
async function ownSignIns(client: Client, user: string): Promise<SignIns> {
  const [log, since] = await Promise.all([
    client.readServerLog(),
    client
      .readMetrics()
      .then((m) => new Date(Date.now() - m.uptimeMs))
      .catch(() => undefined),
  ]);
  const entries = log.entries
    .filter((e) => e.request === "Login" && e.user === user)
    .slice(-SIGN_INS)
    .reverse();
  return { entries, since };
}

/** Studio's own choices, kept in this browser. */
function StudioPreferences({
  theme,
  onTheme,
  current,
}: {
  theme: ThemeChoice;
  onTheme(t: ThemeChoice): void;
  current: Pick<Session, "address" | "name">;
}) {
  const [servers, setServers] = useState<SavedServer[]>(loadServers);
  const [history, setHistory] = useState(loadHistory);
  useEffect(() => onHistory(setHistory), []);
  const themes: { value: ThemeChoice; label: string; icon: "monitor" | "sun" | "moon" }[] = [
    { value: "system", label: "System", icon: "monitor" },
    { value: "light", label: "Light", icon: "sun" },
    { value: "dark", label: "Dark", icon: "moon" },
  ];
  return (
    <div className="settings">
      <header className="page-intro">
        <h1 className="section-title">Studio</h1>
        <p>These choices are kept in this browser only. Other browsers, and other people, keep their own.</p>
      </header>

      <section className="settings-group" aria-labelledby="studio-appearance">
        <h2 id="studio-appearance" className="settings-label">
          Appearance
        </h2>
        <div className="settings-card">
          <div className="settings-row">
            <Icon name="sun" size={16} />
            <span className="text">
              <span className="title">Theme</span>
              <span className="detail">System follows the light or dark setting of your computer.</span>
            </span>
            <span className="seg" role="radiogroup" aria-label="Theme">
              {themes.map((t) => (
                <button key={t.value} type="button" role="radio" className="seg-opt" aria-checked={theme === t.value} onClick={() => onTheme(t.value)}>
                  <Icon name={t.icon} size={13} />
                  {t.label}
                </button>
              ))}
            </span>
          </div>
        </div>
      </section>

      <section className="settings-group" aria-labelledby="studio-servers">
        <h2 id="studio-servers" className="settings-label">
          Saved servers
        </h2>
        <div className="settings-card" role="list" aria-label="Saved servers">
          {servers.map((s) => {
            const here = s.address === current.address && s.name === current.name;
            return (
              <div key={`${s.address} ${s.user}`} className="settings-row" role="listitem">
                <span className="server-dot" style={{ background: s.color }} aria-hidden="true" />
                <span className="text">
                  <span className="title">{s.name}</span>
                  <span className="detail">
                    {s.name !== s.address && `${s.address} · `}as {s.user}
                    {here && " · connected now; a new colour shows from the next login"}
                  </span>
                </span>
                <span className="swatches" role="radiogroup" aria-label={`Colour of ${s.name}`}>
                  {SERVER_COLOURS.map((c) => (
                    <button
                      key={c.value}
                      type="button"
                      role="radio"
                      className="swatch"
                      aria-checked={s.color === c.value}
                      aria-label={c.name}
                      title={c.name}
                      style={{ background: c.value }}
                      onClick={() => setServers(recolourServer(s, c.value))}
                    >
                      {s.color === c.value && <Icon name="check" size={12} />}
                    </button>
                  ))}
                </span>
                <button
                  type="button"
                  className="btn ghost icon tiny"
                  aria-label={`Forget ${s.name}`}
                  title="Forget this server"
                  onClick={() => setServers(forgetServer(s))}
                >
                  <Icon name="trash" size={14} />
                </button>
              </div>
            );
          })}
          {servers.length === 0 && (
            <div className="settings-row">
              <Icon name="server" size={16} />
              <span className="text">
                <span className="detail">No saved servers. Studio saves one each time you log in.</span>
              </span>
            </div>
          )}
        </div>
        <p className="settings-foot">Studio keeps each server's address, user name and colour, never a password.</p>
      </section>

      <section className="settings-group" aria-labelledby="studio-queries">
        <h2 id="studio-queries" className="settings-label">
          Queries
        </h2>
        <div className="settings-card">
          <div className="settings-row">
            <Icon name="history" size={16} />
            <span className="text">
              <span className="title">Query history</span>
              <span className="detail">
                {history.length === 0 ? "Empty." : history.length === 1 ? "One query run from this browser." : `The last ${history.length} queries run from this browser.`}
              </span>
            </span>
            <button type="button" className="btn small" disabled={history.length === 0} onClick={() => setHistory(clearHistory())}>
              Clear history
            </button>
          </div>
        </div>
      </section>
    </div>
  );
}

/** Up to two letters for an avatar: `haller` → HA, `anna.berg` → AB. */
export function initials(name: string): string {
  const parts = name.split(/[._@-]+/).filter(Boolean);
  const letters = parts.length > 1 ? `${parts[0]!.charAt(0)}${parts[1]!.charAt(0)}` : name.slice(0, 2);
  return letters.toUpperCase();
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

/** The detail panel of a user or role: roles or members, grants, actions. */
function Holder({
  kind,
  name,
  builtIn,
  roles,
  allRoles = [],
  grants,
  onAddRole,
  onRemoveRole,
  onRevoke,
  onGrant,
  onPassword,
  onDrop,
}: {
  kind: "user" | "role";
  name: string;
  builtIn: boolean;
  /** A user's roles, or a role's members. */
  roles: string[];
  allRoles?: string[];
  grants: Grant[];
  onAddRole?: (role: string) => Promise<void>;
  onRemoveRole?: (role: string) => Promise<void>;
  onRevoke: (g: Grant) => Promise<void>;
  onGrant: () => void;
  onPassword?: () => void;
  onDrop: () => void;
}) {
  const [adding, setAdding] = useState("");
  const missing = allRoles.filter((r) => !roles.includes(r));
  return (
    <section className="panel preview" aria-label={`${kind === "user" ? "User" : "Role"} ${name}`}>
      <div className="preview-head">
        <Icon name={kind === "user" ? "user" : "shield"} size={16} />
        <span className="title">{name}</span>
        {!builtIn && (
          <span className="tools">
            {onPassword && (
              <button type="button" className="btn ghost icon" aria-label="Set password" title="Set password" onClick={onPassword}>
                <Icon name="key" size={15} />
              </button>
            )}
            <button
              type="button"
              className="btn ghost icon"
              aria-label={kind === "user" ? "Drop user" : "Drop role"}
              title={kind === "user" ? "Drop user" : "Drop role"}
              onClick={onDrop}
            >
              <Icon name="trash" size={15} />
            </button>
          </span>
        )}
      </div>
      {builtIn ? (
        <p className="admin-note">The built-in admin user may do everything. It cannot be changed or dropped here.</p>
      ) : (
        <div className="admin-body">
          <h2 className="label">{kind === "user" ? "Roles" : "Members"}</h2>
          <div className="chips">
            {roles.length === 0 && <span className="faint">None</span>}
            {roles.map((r) => (
              <span key={r} className="chip">
                {r}
                {onRemoveRole && (
                  <button type="button" className="chip-x" aria-label={`Remove role ${r}`} title="Remove" onClick={() => void onRemoveRole(r)}>
                    <Icon name="x" size={11} />
                  </button>
                )}
              </span>
            ))}
          </div>
          {onAddRole && missing.length > 0 && (
            <form
              className="inline-form"
              onSubmit={(e) => {
                e.preventDefault();
                if (adding) void onAddRole(adding).then(() => setAdding(""));
              }}
            >
              <Select small label="Role to add" placeholder="Choose a role…" value={adding} options={missing.map((r) => ({ value: r, label: r }))} onChange={setAdding} />
              <button type="submit" className="btn" disabled={!adding}>
                Add role
              </button>
            </form>
          )}
          <h2 className="label">{kind === "user" ? "Own grants" : "Grants"}</h2>
          <ul className="grant-list">
            {grants.length === 0 && <li className="faint">None</li>}
            {grants.map((g) => (
              <li key={grantLabel(g)}>
                <span className="mono">{grantLabel(g)}</span>
                <button type="button" className="btn ghost icon tiny" aria-label={`Revoke ${grantLabel(g)}`} title="Revoke" onClick={() => void onRevoke(g)}>
                  <Icon name="x" size={13} />
                </button>
              </li>
            ))}
          </ul>
          <div>
            <button type="button" className="btn" onClick={onGrant}>
              <Icon name="key" badge="plus" size={14} />
              Add grant
            </button>
          </div>
        </div>
      )}
    </section>
  );
}

function PasswordDialog({
  title,
  action,
  withName = false,
  onSubmit,
  onClose,
}: {
  title: string;
  action: string;
  withName?: boolean;
  onSubmit: (name: string, password: string) => Promise<void>;
  onClose: () => void;
}) {
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [again, setAgain] = useState("");
  const short = password.length > 0 && [...password].length < MIN_PASSWORD;
  const differ = again.length > 0 && again !== password;
  return (
    <FormDialog
      title={title}
      action={action}
      valid={(!withName || !!name.trim()) && [...password].length >= MIN_PASSWORD && again === password}
      onClose={onClose}
      onSubmit={() => onSubmit(name.trim(), password)}
    >
      {withName && (
        <label className="field">
          <span>Name</span>
          <input className="input" value={name} onChange={(e) => setName(e.target.value)} required spellCheck={false} autoCapitalize="off" />
        </label>
      )}
      <FieldRow>
        <div className="field">
          <label htmlFor="new-password">Password</label>
          <input
            id="new-password"
            className="input"
            type="password"
            autoComplete="new-password"
            aria-describedby="new-password-hint"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
          />
          <span id="new-password-hint" className="hint">
            At least {MIN_PASSWORD} characters.
          </span>
        </div>
        <label className="field">
          <span>Password again</span>
          <input className="input" type="password" autoComplete="new-password" value={again} onChange={(e) => setAgain(e.target.value)} />
        </label>
      </FieldRow>
      {(short || differ) && <div className="faint">{short ? "Too short." : "The passwords differ."}</div>}
    </FormDialog>
  );
}

function GrantDialog({
  holder,
  databases,
  onSubmit,
  onClose,
}: {
  holder: GrantHolder;
  databases: string[];
  onSubmit: (g: Grant) => Promise<void>;
  onClose: () => void;
}) {
  const [privilege, setPrivilege] = useState<Privilege>("read");
  const [database, setDatabase] = useState(databases[0] ?? "");
  const [collection, setCollection] = useState("");
  const scoped = (SCOPED as readonly string[]).includes(privilege);
  const to = "role" in holder ? `role ${holder.role}` : `user ${holder.user}`;
  return (
    <FormDialog
      title={`Grant to ${to}`}
      action="Grant"
      valid={!scoped || !!database.trim()}
      onClose={onClose}
      onSubmit={() => {
        const c = collection.trim().replace(/^\/+|\/+$/g, "");
        const g: Grant = scoped
          ? { privilege: privilege as (typeof SCOPED)[number], database: database.trim(), ...(c ? { collection: c } : {}) }
          : { privilege: privilege as (typeof SERVER)[number] };
        return onSubmit(g);
      }}
    >
      <FieldRow>
        <label className="field">
          <span>Privilege</span>
          <Select<Privilege>
            label="Privilege"
            value={privilege}
            options={[
              ...SCOPED.map((p) => ({ value: p, label: p, group: "On a database or collection" })),
              ...SERVER.map((p) => ({ value: p, label: p, group: "On the server" })),
            ]}
            onChange={setPrivilege}
          />
        </label>
        {scoped && (
          <label className="field">
            <span>Database</span>
            <input className="input" list="grant-databases" value={database} onChange={(e) => setDatabase(e.target.value)} spellCheck={false} />
            <datalist id="grant-databases">
              {databases.map((d) => (
                <option key={d} value={d} />
              ))}
            </datalist>
          </label>
        )}
      </FieldRow>
      {scoped && (
        <>
          <label className="field">
            <span>
              Collection <span className="hint">· empty for the whole database</span>
            </span>
            <input className="input" value={collection} onChange={(e) => setCollection(e.target.value)} spellCheck={false} placeholder="1750/letters" />
          </label>
        </>
      )}
    </FormDialog>
  );
}

function BackupDialog({
  databases,
  onSubmit,
  onClose,
}: {
  databases: string[];
  onSubmit: (database: string) => Promise<void>;
  onClose: () => void;
}) {
  const [database, setDatabase] = useState(databases[0] ?? "");
  return (
    <FormDialog title="Back up a database" action="Back up" valid={!!database} onClose={onClose} onSubmit={() => onSubmit(database)}>
      <label className="field">
        <span>Database</span>
        <Select label="Database" value={database} options={databases.map((d) => ({ value: d, label: d }))} onChange={setDatabase} />
      </label>
      <div className="faint">Writes to the database wait while the copy is made; reads go on.</div>
    </FormDialog>
  );
}

/** The schema sites and the downloaded copies (decision `schema-sources`). */
function SchemaSites({
  state,
  admin,
  onRemoveSite,
  onRefresh,
  onForget,
}: {
  state: SchemaState;
  admin: boolean;
  onRemoveSite(site: string): void;
  onRefresh(url: string): void;
  onForget(url: string): void;
}) {
  const sites = [
    ...state.fixedSites.map((site) => ({ site, fixed: true })),
    ...state.addedSites.map((site) => ({ site, fixed: false })),
  ];
  return (
    <div className="table-wrap">
      <p className="schema-note">
        When a document names its schema by a web address, the server downloads it once from these sites, over HTTPS,
        and keeps the copy for every later check. Addresses inside the server's own network are never reached.
      </p>
      <table className="table" aria-label="Schema sites">
        <thead>
          <tr>
            <th>Site</th>
            <th>Set in</th>
            {admin && <th aria-label="Actions" />}
          </tr>
        </thead>
        <tbody>
          {sites.map(({ site, fixed }) => (
            <tr key={site}>
              <td>
                <span className="cell-name">
                  <Icon name="globe" size={15} />
                  <span>{site}</span>
                </span>
              </td>
              <td title={fixed ? "Change it in urdr.toml or with --allow-schema-host" : undefined}>
                {fixed ? "Server configuration" : "Studio"}
              </td>
              {admin && (
                <td>
                  {!fixed && (
                    <span className="row-actions">
                      <button
                        type="button"
                        className="btn ghost icon tiny"
                        aria-label={`Remove ${site}`}
                        title="Remove site"
                        onClick={() => onRemoveSite(site)}
                      >
                        <Icon name="x" size={14} />
                      </button>
                    </span>
                  )}
                </td>
              )}
            </tr>
          ))}
        </tbody>
      </table>
      {sites.length === 0 && (
        <div className="placeholder">
          {admin ? "No sites yet, so no schema is downloaded. Add one, such as tei-c.org." : "No sites yet. Ask an administrator to add one."}
        </div>
      )}
      <h2 className="section-subtitle">Downloaded schemas</h2>
      <table className="table" aria-label="Downloaded schemas">
        <thead>
          <tr>
            <th>Address</th>
            <th>Downloaded</th>
            <th className="num">Size</th>
            {admin && <th aria-label="Actions" />}
          </tr>
        </thead>
        <tbody>
          {state.copies.map((c) => (
            <tr key={c.url} title={c.source === c.url ? c.url : `${c.url}, from ${c.source}`}>
              <td>
                <span className="cell-name">
                  <Icon name="file" size={15} />
                  <span>{c.url}</span>
                  {c.plainHttp && (
                    <span className="chip" title="Downloaded over plain http, which a user agreed to; it may have been changed on the way. Refresh it to download it again.">
                      plain http
                    </span>
                  )}
                </span>
              </td>
              <td>{formatDate(c.fetched)}</td>
              <td className="num">{formatSize(c.bytes)}</td>
              {admin && (
                <td>
                  <span className="row-actions">
                    <button type="button" className="btn compact" onClick={() => onRefresh(c.url)}>
                      Refresh
                    </button>
                    <button
                      type="button"
                      className="btn ghost icon tiny"
                      aria-label={`Remove the copy of ${c.url}`}
                      title="Remove copy"
                      onClick={() => onForget(c.url)}
                    >
                      <Icon name="trash" size={14} />
                    </button>
                  </span>
                </td>
              )}
            </tr>
          ))}
        </tbody>
      </table>
      {state.copies.length === 0 && <div className="placeholder">No schema downloaded yet.</div>}
    </div>
  );
}
