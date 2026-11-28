// The Settings page (work package ST-06): the user's own account and
// Studio's own preferences; users, roles and grants (spec/protocol §4b);
// backups (§4c); schema sites and downloaded schemas (§4d, decision
// `schema-sources`); the folders and hosts queries may reach (protocol
// 1.15, work package P1-21); indexes (§4a, in Indexes.tsx). Each section shows
// only the actions the user may take; the server still checks each one.
import { Fragment, useCallback, useEffect, useRef, useState } from "react";
import { downloadBackupTo, uploadBackupFrom } from "@urdr/client";
import type { BackupInfo, BackupSink, BackupSource, Client, Grant, GrantHolder, LimitsState, Privileges, RoleInfo, SandboxState, SchemaState, ServerLogEntry, UserInfo } from "@urdr/client";
import { ConfirmDialog, Dialog, FieldError, FormDialog, NameDialog } from "../components/Dialog";
import { Combobox, rank } from "../components/Combobox";
import { AccessTable, Avatar, initials, LevelMeter, levelChange, ServerRights, Switch, type Scope } from "../components/Access";
import { FieldRow } from "../components/Form";
import { Icon } from "../components/Icon";
import { PanelHead } from "../components/PanelHead";
import { Select } from "../components/Select";
import { Splitter } from "../components/Splitter";
import { accessFrom, SERVER_PRIVILEGE_TEXT, SERVER_PRIVILEGES, sourceText, type Level, type ServerPrivilege, type Sourced } from "../lib/access";
import { backupFolderName, backupFolderSink, backupSourceOf, backupZipSink, databaseOfFolder, pickedFolderName } from "../lib/backupCopy";
import { foldersSupported, pickFolder } from "../lib/folderStore";
import { EXPLORER, explorerName, useStoredSize } from "../lib/layout";
import type { Mode } from "../lib/mode";
import type { Permissions } from "../lib/perms";
import { forgetServer, loadServers, recolourServer, SERVER_COLOURS, type SavedServer } from "../lib/servers";
import { hasKeptSession, type Session } from "../lib/session";
import { clearHistory, loadHistory, onHistory } from "../lib/storage";
import type { ThemeChoice } from "../lib/theme";
import { PRESETS, setKeymapPreset, useKeymapPreset } from "../editor/keymaps";
import { formatSize } from "./Browse";
import { Indexes } from "./Indexes";

export type Section = "account" | "studio" | "users" | "roles" | "backups" | "schemas" | "sandbox" | "limits" | "indexes";

/** The sections, in two groups: what is the user's own, and the server's. */
const SECTIONS: { id: Section; label: string; icon: "user" | "monitor" | "users" | "shield" | "backup" | "globe" | "folder" | "server" | "index"; group?: string }[] = [
  { id: "account", label: "My account", icon: "user", group: "You" },
  { id: "studio", label: "Studio", icon: "monitor" },
  { id: "users", label: "Users", icon: "users", group: "Server" },
  { id: "roles", label: "Roles", icon: "shield" },
  { id: "backups", label: "Backups", icon: "backup" },
  { id: "schemas", label: "Schema sites", icon: "globe" },
  { id: "sandbox", label: "Folders and hosts", icon: "folder" },
  { id: "limits", label: "Limits", icon: "server" },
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
  | { kind: "token" }
  | { kind: "grant"; holder: GrantHolder }
  | { kind: "drop-user"; name: string }
  | { kind: "drop-role"; name: string }
  | { kind: "duplicate-role"; role: RoleInfo }
  | { kind: "backup" }
  | { kind: "restore"; backup: BackupInfo }
  | { kind: "delete-backup"; backup: BackupInfo }
  | { kind: "upload-backup"; source: BackupSource; folder: string }
  | { kind: "add-site" }
  | { kind: "remove-site"; site: string }
  | { kind: "forget-schema"; url: string }
  | { kind: "open-folder" }
  | { kind: "open-host" }
  | { kind: "close-folder"; path: string }
  | { kind: "close-host"; host: string }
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
  /** Edit shows only the You group; Manage adds the Server group
   * (decision `studio-modes`). Manage when not given. */
  mode?: Mode;
  /** A section to show, such as a search command asks for. */
  goto?: { section: Section; n: number };
}

/** The user's own sign-ins from the server log, and how long it reaches back. */
interface SignIns {
  entries: ServerLogEntry[];
  /** Since when the server has been running, if it says. */
  since?: Date;
}

/** Sign-ins shown on My account. */
const SIGN_INS = 5;

export function Admin({ client, session, perms, theme, onTheme, onChanged, onLogOut, mode = "manage", goto }: AdminProps) {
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
  const [sandbox, setSandbox] = useState<SandboxState>();
  const [limits, setLimits] = useState<LimitsState>();
  const [databases, setDatabases] = useState<string[]>([]);
  const [selected, setSelected] = useState<string>();
  const [filter, setFilter] = useState("");
  /** For administrators: each user's latest sign-in since the server started. */
  const [lastSeen, setLastSeen] = useState<Map<string, Date>>();
  const [busy, setBusy] = useState(false);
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
        if (section === "users" && admin) setLastSeen(await lastSignIns(client).catch(() => undefined));
      }
      if (section === "backups") {
        const [b, d] = await Promise.all([client.listBackups(), client.listDatabases()]);
        setBackups(b);
        setDatabases(d);
      }
      if (section === "schemas") setSchemas(await client.listSchemas());
      if (section === "sandbox") setSandbox(await client.listSandbox());
      if (section === "limits") setLimits(await client.limits());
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
    setFilter("");
  };

  /** Sets a holder's own level on a scope: revokes what differs, grants the new level. */
  const setLevel = (holder: GrantHolder, own: Grant[], scope: Scope, level: Level) =>
    change(async () => {
      const { revoke, grant } = levelChange(own, scope, level);
      for (const g of revoke) await client.revoke(holder, g);
      if (grant) await client.grant(holder, grant);
    });

  const setServerRight = (holder: GrantHolder, privilege: ServerPrivilege, on: boolean) =>
    change(() => (on ? client.grant(holder, { privilege }) : client.revoke(holder, { privilege })));

  /** Runs a change, then reloads the section and the user's permissions. */
  const change = async (run: () => Promise<unknown>, done?: string) => {
    setNotice(undefined);
    setBusy(true);
    try {
      await run();
      if (done) setNotice({ kind: "ok", text: done });
    } catch (e) {
      setNotice({ kind: "error", text: message(e) });
    }
    await load();
    setBusy(false);
    onChanged();
  };

  const [explorerWidth, setExplorerWidth] = useStoredSize(explorerName("admin"), EXPLORER, "explorer");
  // Schema sites, folders and hosts are the administrators' to change, so
  // only they see them. In Edit only the user's own sections show.
  const visible = SECTIONS.filter(
    (s) =>
      (manager || (s.id !== "users" && s.id !== "roles")) &&
      (admin || (s.id !== "schemas" && s.id !== "sandbox" && s.id !== "limits")) &&
      (mode === "manage" || s.id === "account" || s.id === "studio"),
  );
  // A section asked for, and back to My account when the one shown goes
  // away (a switch to Edit).
  useEffect(() => {
    if (goto) go(goto.section);
    // Only a new request moves; `go` only sets state.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [goto?.n]);
  useEffect(() => {
    if (!visible.some((s) => s.id === section)) go("account");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mode]);
  /** The folder input Upload a backup opens. */
  const backupFolder = useRef<HTMLInputElement | null>(null);

  /**
   * Downloads a backup into a folder the user picks where the browser can
   * open folders, or else as a zip file (decision `backup-transfer`).
   */
  const downloadBackup = async (b: BackupInfo) => {
    const name = backupFolderName(b.database, b.id);
    let sink: BackupSink;
    let archive: (() => Promise<Blob>) | undefined;
    try {
      if (foldersSupported()) {
        sink = await backupFolderSink(await pickFolder("urdr-backup"));
      } else {
        ({ sink, archive } = backupZipSink(name));
      }
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return;
      setNotice({ kind: "error", text: message(e) });
      return;
    }
    setNotice({ kind: "ok", text: `Downloading the backup of ${b.database}…` });
    setBusy(true);
    try {
      const got = await downloadBackupTo(client, b.database, b.id, sink);
      if (archive) {
        const url = URL.createObjectURL(await archive());
        Object.assign(document.createElement("a"), { href: url, download: `${name}.zip` }).click();
        setTimeout(() => URL.revokeObjectURL(url), 60_000);
      }
      setNotice({
        kind: "ok",
        text: `Downloaded the backup of ${b.database} taken ${formatDate(b.created)}: ${got.files.toLocaleString()} files, ${formatSize(got.bytes)}${archive ? `, as ${name}.zip` : ""}. Upload a backup brings it to a server again.`,
      });
    } catch (e) {
      setNotice({ kind: "error", text: `The download of the backup of ${b.database} stopped: ${message(e)}` });
    }
    setBusy(false);
  };

  /** The folder the user picked for Upload a backup: asks which database it is of. */
  const onBackupFolder = (files: FileList | null) => {
    const list = [...(files ?? [])];
    if (backupFolder.current) backupFolder.current.value = "";
    if (list.length === 0) return;
    try {
      const folder = pickedFolderName(list);
      setModal({ kind: "upload-backup", source: backupSourceOf(list), folder });
    } catch (e) {
      setNotice({ kind: "error", text: message(e) });
    }
  };

  const user = section === "users" ? users?.find((u) => u.name === selected) : undefined;
  const role = section === "roles" ? roles?.find((r) => r.name === selected) : undefined;

  return (
    <>
      <input
        ref={(el) => {
          // React has no prop for it: the picker chooses a folder, and
          // each file carries its path inside it.
          el?.setAttribute("webkitdirectory", "");
          backupFolder.current = el;
        }}
        type="file"
        hidden
        aria-label="Upload a backup folder"
        onChange={(e) => onBackupFolder(e.target.files)}
      />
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
      {(section === "account" || section === "studio" || section === "limits") && (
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
                onToken={() => setModal({ kind: "token" })}
                onLogOut={onLogOut}
              />
            )}
            {section === "studio" && <StudioPreferences theme={theme} onTheme={onTheme} current={session} />}
            {section === "limits" && admin && limits && (
              <Limits
                state={limits}
                busy={busy}
                onSet={(cores) =>
                  change(
                    () => (cores ? client.setQueryCores(cores) : client.forgetQueryCores()),
                    cores
                      ? `A query may now use ${cores} ${cores === 1 ? "core" : "cores"}. Queries already running keep theirs.`
                      : "The number set here is forgotten.",
                  )
                }
              />
            )}
          </section>
        </main>
      )}
      {section !== "indexes" && section !== "account" && section !== "studio" && section !== "limits" && (
        <main className="browse">
          <section className={section === "users" ? "panel listing people-list" : "panel listing"} aria-label={SECTIONS.find((s) => s.id === section)?.label}>
            <div className="listing-head">
              <h1 className="section-title">{SECTIONS.find((s) => s.id === section)?.label}</h1>
              <span className="actions">
                {section === "users" && (
                  <label className="filter-field">
                    <Icon name="search" size={13} />
                    <input aria-label="Filter users" placeholder="Filter users" value={filter} onChange={(e) => setFilter(e.target.value)} spellCheck={false} />
                  </label>
                )}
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
                {section === "sandbox" && admin && (
                  <>
                    <button type="button" className="btn" onClick={() => setModal({ kind: "open-host" })}>
                      <Icon name="globe" badge="plus" size={14} />
                      Open host
                    </button>
                    <button
                      type="button"
                      className="btn primary"
                      disabled={!sandbox || sandbox.folderRoots.length === 0}
                      title={sandbox && sandbox.folderRoots.length === 0 ? "The server's configuration names no folder root" : undefined}
                      onClick={() => setModal({ kind: "open-folder" })}
                    >
                      <Icon name="folder" badge="plus" size={14} />
                      Open folder
                    </button>
                  </>
                )}
                {section === "backups" && admin && (
                  <button type="button" className="btn" disabled={busy} onClick={() => backupFolder.current?.click()}>
                    <Icon name="upload" size={14} />
                    Upload a backup
                  </button>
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
                      {lastSeen && <th>Last sign-in</th>}
                    </tr>
                  </thead>
                  <tbody>
                    {users
                      .filter((u) => !filter.trim() || u.name.toLowerCase().includes(filter.trim().toLowerCase()) || u.roles.some((r) => r.includes(filter.trim())))
                      .map((u) => {
                        const builtIn = u.name === "admin";
                        const nothing = !builtIn && u.roles.length === 0 && u.grants.length === 0;
                        const seen = lastSeen?.get(u.name);
                        return (
                          <tr key={u.name} className="clickable" aria-selected={selected === u.name} onClick={() => setSelected(u.name)}>
                            <td>
                              <button type="button" className="cell-name">
                                <Avatar name={u.name} size={22} />
                                <span>{u.name}</span>
                                {builtIn && <span className="chip accent small">built-in</span>}
                                {nothing && (
                                  <span className="chip copper small" title="No roles and no grants: this user can log in but open nothing">
                                    no access
                                  </span>
                                )}
                              </button>
                            </td>
                            <td>
                              <span className="chips tight">
                                {u.roles.map((r) => (
                                  <span key={r} className="chip small">
                                    {r}
                                  </span>
                                ))}
                                {u.grants.length > 0 && (
                                  <span className="chip small ghost" title="Grants of the user's own, outside any role">
                                    +{u.grants.length} own
                                  </span>
                                )}
                              </span>
                            </td>
                            {lastSeen && <td className="muted">{seen ? ago(seen) : "—"}</td>}
                          </tr>
                        );
                      })}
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
                      <th>Allows</th>
                    </tr>
                  </thead>
                  <tbody>
                    {[{ name: "admin", grants: [] as Grant[] }, ...roles].map((r) => {
                      const builtIn = r.name === "admin" && !roles.includes(r as RoleInfo);
                      const members = users?.filter((u) => u.roles.includes(r.name)).map((u) => u.name) ?? [];
                      return (
                        <tr key={r.name} className="clickable" aria-selected={selected === r.name} onClick={() => setSelected(r.name)}>
                          <td>
                            <button type="button" className="cell-name">
                              <Icon name="shield" size={15} />
                              <span>{r.name}</span>
                              {builtIn && <span className="chip accent small">built-in</span>}
                            </button>
                          </td>
                          <td>
                            {members.length ? (
                              <span className="stack" title={members.join(", ")}>
                                {members.slice(0, 5).map((m) => (
                                  <Avatar key={m} name={m} size={22} />
                                ))}
                                {members.length > 5 && <span className="more">+{members.length - 5}</span>}
                              </span>
                            ) : (
                              <span className="faint">No members</span>
                            )}
                          </td>
                          <td className="muted">{builtIn ? "Everything" : roleSummary(accessFrom(r.grants.map((grant) => ({ grant }))))}</td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
                {roles.length === 0 && <div className="placeholder">No roles of your own yet. A role gives several people the same access.</div>}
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
                              aria-label={`Download backup ${b.id} of ${b.database}`}
                              title={foldersSupported() ? "Download into a folder" : "Download as a zip"}
                              disabled={busy}
                              onClick={() => void downloadBackup(b)}
                            >
                              <Icon name="download" size={14} />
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
            {section === "sandbox" && sandbox && (
              <Openings
                state={sandbox}
                busy={busy}
                onWritable={(path, writable) =>
                  change(
                    () => client.openFolder(path, writable),
                    writable ? `Queries may now write in ${path}.` : `${path} is now read only.`,
                  )
                }
                onCloseFolder={(path) => setModal({ kind: "close-folder", path })}
                onCloseHost={(host) => setModal({ kind: "close-host", host })}
              />
            )}
          </section>
          {user && (
            <UserPanel
              key={`user:${user.name}`}
              user={user}
              roles={roles ?? []}
              databases={databases}
              seen={lastSeen ? (lastSeen.get(user.name) ?? null) : undefined}
              busy={busy}
              onRole={(r, on) => change(() => (on ? client.addRole(user.name, r) : client.removeRole(user.name, r)))}
              onLevel={(scope, level) => setLevel({ user: user.name }, user.grants, scope, level)}
              onServer={(p, on) => setServerRight({ user: user.name }, p, on)}
              onCollection={() => setModal({ kind: "grant", holder: { user: user.name } })}
              onPassword={() => setModal({ kind: "password", user: user.name, own: false })}
              onDrop={() => setModal({ kind: "drop-user", name: user.name })}
            />
          )}
          {section === "roles" && selected === "admin" && !role && (
            <section className="panel preview detail-panel" aria-label="Role admin">
              <div className="detail-head">
                <span className="role-badge">
                  <Icon name="shield" size={20} />
                </span>
                <div className="who">
                  <h2 className="name">admin</h2>
                  <span className="detail">Built-in role</span>
                </div>
              </div>
              <p className="admin-note">
                The built-in admin role allows every action, including reading the server log, and cannot be changed or dropped.
                Its members: {users?.filter((u) => u.roles.includes("admin")).map((u) => u.name).join(", ") || "none"}.
              </p>
            </section>
          )}
          {role && (
            <RolePanel
              key={`role:${role.name}`}
              role={role}
              users={users ?? []}
              databases={databases}
              busy={busy}
              onMember={(u, on) => change(() => (on ? client.addRole(u, role.name) : client.removeRole(u, role.name)))}
              onLevel={(scope, level) => setLevel({ role: role.name }, role.grants, scope, level)}
              onServer={(p, on) => setServerRight({ role: role.name }, p, on)}
              onCollection={() => setModal({ kind: "grant", holder: { role: role.name } })}
              onDuplicate={() => setModal({ kind: "duplicate-role", role })}
              onDrop={() => setModal({ kind: "drop-role", name: role.name })}
            />
          )}
        </main>
      )}
      {modal?.kind === "new-user" && (
        <NewUserDialog
          roles={roles?.map((r) => r.name) ?? []}
          onClose={() => setModal(undefined)}
          onSubmit={async (name, password, picked) => {
            await client.createUser(name, password);
            for (const r of picked) await client.addRole(name, r);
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
      {modal?.kind === "token" && <TokenDialog client={client} onClose={() => setModal(undefined)} />}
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
      {modal?.kind === "duplicate-role" && (
        <NameDialog
          title={`Duplicate role ${modal.role.name}`}
          label="Name of the copy"
          action="Duplicate"
          initial={`${modal.role.name}-copy`}
          onClose={() => setModal(undefined)}
          onSubmit={async (name) => {
            await client.createRole(name);
            for (const g of modal.role.grants) await client.grant({ role: name }, g);
            setSelected(name);
            setNotice({ kind: "ok", text: `Role ${name} has the grants of ${modal.role.name}, and no members yet.` });
            await load();
          }}
        />
      )}
      {modal?.kind === "grant" && (
        <GrantDialog
          holder={modal.holder}
          scopedOnly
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
      {modal?.kind === "open-folder" && sandbox && (
        <OpenFolderDialog
          roots={sandbox.folderRoots}
          onClose={() => setModal(undefined)}
          onSubmit={async (path, writable) => {
            setSandbox(await client.openFolder(path, writable));
            setNotice({ kind: "ok", text: writable ? `Queries may now read and write in ${path}.` : `Queries may now read ${path}.` });
          }}
        />
      )}
      {modal?.kind === "open-host" && (
        <NameDialog
          title="Open a host to queries"
          lead="Queries of users with the network grant may then fetch from it, over HTTPS."
          label="Host, such as api.example.org or *.example.org"
          action="Open"
          note={() => "Add :PORT for another port, or write http://name to allow plain http from a host inside your network."}
          onClose={() => setModal(undefined)}
          onSubmit={async (host) => {
            setSandbox(await client.openHost(host.trim()));
            setNotice({ kind: "ok", text: `Queries may now fetch from ${host.trim()}.` });
          }}
        />
      )}
      {modal?.kind === "close-folder" && (
        <ConfirmDialog
          title="Close folder"
          action="Close folder"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            setSandbox(await client.closeFolder(modal.path));
          }}
        >
          Close <b>{modal.path}</b>? Queries can no longer read or write there. The files themselves stay as they are.
        </ConfirmDialog>
      )}
      {modal?.kind === "close-host" && (
        <ConfirmDialog
          title="Close host"
          action="Close host"
          onClose={() => setModal(undefined)}
          onConfirm={async () => {
            setSandbox(await client.closeHost(modal.host));
          }}
        >
          Close <b>{modal.host}</b>? Queries can no longer fetch from it.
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
      {modal?.kind === "upload-backup" && (
        <NameDialog
          title={`Upload the backup in ${modal.folder}`}
          label="A backup of the database"
          action="Upload"
          initial={databaseOfFolder(modal.folder)}
          onClose={() => setModal(undefined)}
          onSubmit={async (name) => {
            const b = await uploadBackupFrom(client, modal.source, name);
            setNotice({
              kind: "ok",
              text: `Uploaded a backup of ${b.database} taken ${formatDate(b.created)}: ${b.records.toLocaleString()} records, ${formatSize(b.bytes)}. Restore makes a database from it.`,
            });
            await load();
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
  onToken,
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
  onToken(): void;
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
            <Icon name="key" size={16} />
            <span className="text">
              <span className="title">Login token for a script</span>
              <span className="detail">Lets a script, the shell or the HTTP API log in as you for an hour, without your password.</span>
            </span>
            <button type="button" className="btn small" onClick={onToken}>
              Create token…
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

/** Makes a login token for scripts (decision `login-tokens`), as the
 * shell's `\\token` does: shown once, to copy, and revocable at once. */
function TokenDialog({ client, onClose }: { client: Client; onClose: () => void }) {
  const [token, setToken] = useState<{ token: string; expiresInSeconds: number }>();
  const [state, setState] = useState<"idle" | "busy" | "revoked">("idle");
  const [error, setError] = useState<string>();
  const [copied, setCopied] = useState(false);
  const minutes = token ? Math.round(token.expiresInSeconds / 60) : 60;
  return (
    <Dialog title="Login token for a script" lead="A token logs in as you without your password, until it expires, your password changes, the server restarts or you revoke it." onClose={onClose}>
      <div className="dialog-form">
        {!token ? (
          <p className="faint">
            Use it as <span className="mono">URDR_TOKEN</span> for <span className="mono">urdr shell</span>, as <span className="mono">token</span> in a client&apos;s login, or as{" "}
            <span className="mono">Authorization: Bearer …</span> for the HTTP API. Studio shows it only once.
          </p>
        ) : (
          <label className="field">
            <span>{state === "revoked" ? "Token (revoked)" : `Token · valid for ${minutes} minutes`}</span>
            <input className="input mono" readOnly value={token.token} aria-label="Token" onFocus={(e) => e.currentTarget.select()} />
          </label>
        )}
        {error && (
          <div className="notice error" role="alert">
            {error}
          </div>
        )}
        <div className="buttons">
          {token && state !== "revoked" && (
            <button
              type="button"
              className="btn ghost"
              disabled={state === "busy"}
              onClick={async () => {
                setState("busy");
                try {
                  await client.revokeToken(token.token);
                  setState("revoked");
                } catch (e) {
                  setError(e instanceof Error ? e.message : String(e));
                  setState("idle");
                }
              }}
            >
              Revoke
            </button>
          )}
          {token && state !== "revoked" && (
            <button
              type="button"
              className="btn"
              onClick={async () => {
                await navigator.clipboard?.writeText(token.token);
                setCopied(true);
              }}
            >
              {copied ? "Copied" : "Copy"}
            </button>
          )}
          {!token ? (
            <button
              type="button"
              className="btn primary"
              disabled={state === "busy"}
              onClick={async () => {
                setState("busy");
                setError(undefined);
                try {
                  setToken(await client.createToken());
                } catch (e) {
                  setError(e instanceof Error ? e.message : String(e));
                }
                setState("idle");
              }}
            >
              Create token
            </button>
          ) : (
            <button type="button" className="btn primary" onClick={onClose}>
              Done
            </button>
          )}
        </div>
      </div>
    </Dialog>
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
  const keys = useKeymapPreset();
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

      <section className="settings-group" aria-labelledby="studio-editor">
        <h2 id="studio-editor" className="settings-label">
          Editor
        </h2>
        <div className="settings-card">
          <div className="settings-row">
            <Icon name="keyboard" size={16} />
            <span className="text">
              <span className="title">Keys</span>
              <span className="detail">{PRESETS.find((p) => p.value === keys)?.detail} The editor's right-click menu shows each action's key.</span>
            </span>
            <span className="seg" role="radiogroup" aria-label="Keys">
              {PRESETS.map((p) => (
                <button key={p.value} type="button" role="radio" className="seg-opt" aria-checked={keys === p.value} onClick={() => setKeymapPreset(p.value)}>
                  {p.label}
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

/** A role: its members, and its access per database and on the server. */
function RolePanel({
  role,
  users,
  databases,
  busy,
  onMember,
  onLevel,
  onServer,
  onCollection,
  onDuplicate,
  onDrop,
}: {
  role: RoleInfo;
  users: UserInfo[];
  databases: string[];
  busy: boolean;
  onMember(user: string, on: boolean): void;
  onLevel(scope: Scope, level: Level): void;
  onServer(privilege: ServerPrivilege, on: boolean): void;
  onCollection(): void;
  onDuplicate(): void;
  onDrop(): void;
}) {
  const [adding, setAdding] = useState("");
  const members = users.filter((u) => u.roles.includes(role.name));
  const others = users.filter((u) => u.name !== "admin" && !u.roles.includes(role.name));
  const summary = roleSummary(accessFrom(role.grants.map((grant) => ({ grant }))));
  return (
    <section className="panel preview detail-panel" aria-label={`Role ${role.name}`}>
      <div className="detail-head">
        <span className="role-badge">
          <Icon name="shield" size={20} />
        </span>
        <div className="who">
          <h2 className="name">{role.name}</h2>
          <span className="detail">
            {members.length === 1 ? "1 member" : `${members.length} members`} · {summary.charAt(0).toLowerCase() + summary.slice(1)}
          </span>
        </div>
        <span className="tools">
          <button type="button" className="btn small" onClick={onDuplicate}>
            <Icon name="copy" size={14} />
            Duplicate…
          </button>
          <button type="button" className="btn ghost icon" aria-label="Drop role" title="Drop role" onClick={onDrop}>
            <Icon name="trash" size={15} />
          </button>
        </span>
      </div>
      <div className="settings">
        <section className="settings-group" aria-labelledby="role-members">
          <h2 id="role-members" className="settings-label">
            Members
          </h2>
          <div className="settings-card">
            <div role="list" aria-label={`Members of ${role.name}`}>
              {members.map((u) => (
                <div key={u.name} className="settings-row" role="listitem">
                  <Avatar name={u.name} />
                  <span className="text">
                    <span className="title">{u.name}</span>
                  </span>
                  <button type="button" className="btn ghost small" disabled={busy} aria-label={`Remove ${u.name}`} onClick={() => onMember(u.name, false)}>
                    Remove
                  </button>
                </div>
              ))}
              {members.length === 0 && (
                <div className="settings-row">
                  <Icon name="users" size={16} />
                  <span className="text">
                    <span className="detail">No members yet.</span>
                  </span>
                </div>
              )}
            </div>
            {others.length > 0 && (
              <form
                className="access-foot"
                onSubmit={(e) => {
                  e.preventDefault();
                  if (adding) {
                    onMember(adding, true);
                    setAdding("");
                  }
                }}
              >
                <Select small label="Member to add" placeholder="Choose a user…" value={adding} options={others.map((u) => ({ value: u.name, label: u.name }))} onChange={setAdding} />
                <button type="submit" className="btn small" disabled={!adding || busy}>
                  <Icon name="user" badge="plus" size={14} />
                  Add member
                </button>
              </form>
            )}
          </div>
        </section>
        <section className="settings-group" aria-labelledby="role-databases">
          <h2 id="role-databases" className="settings-label">
            Databases
          </h2>
          <AccessTable holder={`role ${role.name}`} databases={databases} own={role.grants} busy={busy} onLevel={onLevel} onCollection={onCollection} />
        </section>
        <section className="settings-group" aria-labelledby="role-server">
          <h2 id="role-server" className="settings-label">
            On the server
          </h2>
          <ServerRights holder={`role ${role.name}`} own={role.grants} busy={busy} onChange={onServer} />
        </section>
      </div>
    </section>
  );
}

/** "now", "12 min ago", "3 h ago", "yesterday", or the date. */
function ago(d: Date, now = Date.now()): string {
  const min = Math.round((now - d.getTime()) / 60_000);
  if (min < 1) return "now";
  if (min < 60) return `${min} min ago`;
  const h = Math.round(min / 60);
  if (h < 24) return `${h} h ago`;
  if (h < 48) return "yesterday";
  return d.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
}

/** Each user's newest successful sign-in in the server log, which only administrators may read. */
async function lastSignIns(client: Client): Promise<Map<string, Date>> {
  const seen = new Map<string, Date>();
  for (const e of (await client.readServerLog()).entries) {
    if (e.request === "Login" && e.outcome === "ok") seen.set(e.user, e.started);
  }
  return seen;
}

/** A user: their roles as switches, their access per database and on the server. */
function UserPanel({
  user,
  roles,
  databases,
  seen,
  busy,
  onRole,
  onLevel,
  onServer,
  onCollection,
  onPassword,
  onDrop,
}: {
  user: UserInfo;
  roles: RoleInfo[];
  databases: string[];
  /** Their last sign-in; `null` when none since the server started, `undefined` when unknown. */
  seen?: Date | null;
  busy: boolean;
  onRole(role: string, on: boolean): void;
  onLevel(scope: Scope, level: Level): void;
  onServer(privilege: ServerPrivilege, on: boolean): void;
  onCollection(): void;
  onPassword(): void;
  onDrop(): void;
}) {
  const builtIn = user.name === "admin";
  const theirs = roles.filter((r) => user.roles.includes(r.name)).map((r) => ({ role: r.name, grants: r.grants }));
  const summary = [
    user.roles.length ? `${user.roles.length === 1 ? "Role" : "Roles"} ${user.roles.join(", ")}` : "No roles",
    seen ? `signed in ${ago(seen)}` : seen === null ? "no sign-in since the server started" : "",
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <section className="panel preview detail-panel" aria-label={`User ${user.name}`}>
      <div className="detail-head">
        <Avatar name={user.name} size={40} />
        <div className="who">
          <h2 className="name">{user.name}</h2>
          <span className="detail">{builtIn ? "Built-in administrator" : summary}</span>
        </div>
        {!builtIn && (
          <span className="tools">
            <button type="button" className="btn small" onClick={onPassword}>
              <Icon name="key" size={14} />
              Set password…
            </button>
            <button type="button" className="btn ghost icon" aria-label="Drop user" title="Drop user" onClick={onDrop}>
              <Icon name="trash" size={15} />
            </button>
          </span>
        )}
      </div>
      {builtIn ? (
        <p className="admin-note">The built-in admin user may do everything. It cannot be changed or dropped here.</p>
      ) : (
        <div className="settings">
          <section className="settings-group" aria-labelledby="user-roles">
            <h2 id="user-roles" className="settings-label">
              Roles
            </h2>
            <div className="settings-card" role="list" aria-label={`Roles of ${user.name}`}>
              {roles.map((r) => {
                const access = accessFrom(r.grants.map((grant) => ({ grant })));
                return (
                  <div key={r.name} className="settings-row" role="listitem">
                    <Icon name="shield" size={16} />
                    <span className="text">
                      <span className="title">{r.name}</span>
                      <span className="detail">{roleSummary(access)}</span>
                    </span>
                    <Switch label={`Role ${r.name}`} checked={user.roles.includes(r.name)} disabled={busy} onChange={(on) => onRole(r.name, on)} />
                  </div>
                );
              })}
              {roles.length === 0 && (
                <div className="settings-row">
                  <Icon name="shield" size={16} />
                  <span className="text">
                    <span className="detail">No roles yet. Create one under Roles to give several people the same access.</span>
                  </span>
                </div>
              )}
            </div>
          </section>
          <section className="settings-group" aria-labelledby="user-databases">
            <h2 id="user-databases" className="settings-label">
              Databases
            </h2>
            <AccessTable holder={user.name} databases={databases} own={user.grants} roles={theirs} busy={busy} onLevel={onLevel} onCollection={onCollection} />
          </section>
          <section className="settings-group" aria-labelledby="user-server">
            <h2 id="user-server" className="settings-label">
              On the server
            </h2>
            <ServerRights holder={user.name} own={user.grants} roles={theirs} busy={busy} onChange={onServer} />
          </section>
        </div>
      )}
    </section>
  );
}

/** What a role allows, in a few words: "Write on 2 databases, create databases". */
export function roleSummary(access: ReturnType<typeof accessFrom>): string {
  const parts: string[] = [];
  for (const [level, word] of [
    [3, "Manage"],
    [2, "Write"],
    [1, "Read"],
  ] as const) {
    const on = access.databases.filter((d) => d.level === level).map((d) => d.database);
    const colls = access.databases.flatMap((d) => d.collections.filter((c) => c.level === level).map((c) => `${d.database}/${c.path}`));
    const all = [...on, ...colls];
    if (all.length === 1) parts.push(`${word} on ${all[0]}`);
    else if (all.length > 1) parts.push(`${word} on ${all.length} ${colls.length ? "places" : "databases"}`);
  }
  for (const p of SERVER_PRIVILEGES) if (access.server.has(p)) parts.push(SERVER_PRIVILEGE_TEXT[p].title.toLowerCase());
  const text = parts.join(", ");
  return text ? text.charAt(0).toUpperCase() + text.slice(1) : "Allows nothing yet";
}

/** A new user: name, password (typed or generated) and roles. */
function NewUserDialog({
  roles,
  onSubmit,
  onClose,
}: {
  roles: string[];
  onSubmit: (name: string, password: string, roles: string[]) => Promise<void>;
  onClose: () => void;
}) {
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [again, setAgain] = useState("");
  const [shown, setShown] = useState(false);
  const [picked, setPicked] = useState<string[]>([]);
  const short = password.length > 0 && [...password].length < MIN_PASSWORD;
  const differ = !shown && again.length > 0 && again !== password;
  const generate = () => {
    const p = generatePassword();
    setPassword(p);
    setAgain(p);
    setShown(true);
  };
  return (
    <FormDialog
      title="New user"
      lead="They log in with this name and password. Their roles decide what they may read and change."
      action="Create"
      valid={!!name.trim() && [...password].length >= MIN_PASSWORD && (shown || again === password)}
      onClose={onClose}
      onSubmit={() => onSubmit(name.trim(), password, picked)}
    >
      <label className="field">
        <span>Name</span>
        <input className="input" value={name} onChange={(e) => setName(e.target.value)} required spellCheck={false} autoCapitalize="off" />
      </label>
      <FieldRow>
        <div className="field">
          {/* Generate sits on the label's line: it costs no room and does not
              narrow the field. */}
          <span className="label-row">
            <label htmlFor="new-user-password">Password</label>
            <button type="button" className="btn link label-action" aria-label="Generate a password" title="Generate a strong password" onClick={generate}>
              <Icon name="key" size={13} />
              Generate
            </button>
          </span>
          <input
            id="new-user-password"
            className="input"
            type={shown ? "text" : "password"}
            autoComplete="new-password"
            aria-describedby="new-user-password-hint"
            value={password}
            onChange={(e) => {
              setPassword(e.target.value);
              if (shown) setAgain(e.target.value);
            }}
            spellCheck={false}
          />
          {short ? (
            <FieldError>Too short.</FieldError>
          ) : (
            <span id="new-user-password-hint" className="hint">
              At least {MIN_PASSWORD} characters.
            </span>
          )}
        </div>
        {!shown && (
          <label className="field">
            <span>Password again</span>
            <input className="input" type="password" autoComplete="new-password" value={again} onChange={(e) => setAgain(e.target.value)} />
            {differ && <FieldError>The passwords differ.</FieldError>}
          </label>
        )}
      </FieldRow>
      {shown && password && (
        <div className="dialog-note">
          Shown so you can pass it on.{" "}
          <button type="button" className="btn link inline" onClick={() => void navigator.clipboard?.writeText(password)}>
            Copy
          </button>
        </div>
      )}
      {roles.length > 0 && (
        <fieldset className="field check-list">
          <legend>Roles</legend>
          {roles.map((r) => (
            <label key={r} className="check">
              <input
                type="checkbox"
                checked={picked.includes(r)}
                onChange={(e) => setPicked(e.target.checked ? [...picked, r] : picked.filter((x) => x !== r))}
              />
              {r}
            </label>
          ))}
        </fieldset>
      )}
    </FormDialog>
  );
}

/** A random password of 20 letters and digits, from the browser's secure random source. */
export function generatePassword(length = 20): string {
  const chars = "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
  const out: string[] = [];
  const bytes = new Uint8Array(1);
  while (out.length < length) {
    crypto.getRandomValues(bytes);
    // Reject the top of the range so every character is equally likely.
    if (bytes[0]! < 256 - (256 % chars.length)) out.push(chars[bytes[0]! % chars.length]!);
  }
  return out.join("");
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
          {short ? (
            <FieldError>Too short.</FieldError>
          ) : (
            <span id="new-password-hint" className="hint">
              At least {MIN_PASSWORD} characters.
            </span>
          )}
        </div>
        <label className="field">
          <span>Password again</span>
          <input className="input" type="password" autoComplete="new-password" value={again} onChange={(e) => setAgain(e.target.value)} />
          {differ && <FieldError>The passwords differ.</FieldError>}
        </label>
      </FieldRow>
    </FormDialog>
  );
}

function GrantDialog({
  holder,
  databases,
  scopedOnly = false,
  onSubmit,
  onClose,
}: {
  holder: GrantHolder;
  databases: string[];
  /** Only a level on a collection: the access table sets the rest. */
  scopedOnly?: boolean;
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
      title={scopedOnly ? `Grant on a collection to ${to}` : `Grant to ${to}`}
      action="Grant"
      valid={!scoped || (!!database.trim() && (!scopedOnly || !!collection.trim().replace(/^\/+|\/+$/g, "")))}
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
              ...(scopedOnly ? [] : SERVER.map((p) => ({ value: p, label: p, group: "On the server" }))),
            ]}
            onChange={setPrivilege}
          />
        </label>
        {scoped && (
          <label className="field">
            <span>Database</span>
            <Combobox
              label="Database"
              className="input"
              value={database}
              onChange={setDatabase}
              suggest={async (typed) => rank(databases.map((d) => ({ value: d })), typed)}
            />
          </label>
        )}
      </FieldRow>
      {scoped && (
        <>
          <label className="field">
            <span>
              Collection {!scopedOnly && <span className="hint">· empty for the whole database</span>}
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
    <FormDialog
      title="Back up a database"
      lead="Writes to the database wait while the copy is made; reads go on."
      action="Back up"
      valid={!!database}
      onClose={onClose}
      onSubmit={() => onSubmit(database)}
    >
      <label className="field">
        <span>Database</span>
        <Select label="Database" value={database} options={databases.map((d) => ({ value: d, label: d }))} onChange={setDatabase} />
      </label>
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

/** Where the server's own path separator is, judged from a root. */
const separator = (root: string) => (root.includes("\\") && !root.includes("/") ? "\\" : "/");

/** Opens a folder under one of `roots`, read only unless asked. */
function OpenFolderDialog({
  roots,
  onSubmit,
  onClose,
}: {
  roots: string[];
  onSubmit(path: string, writable: boolean): Promise<void>;
  onClose(): void;
}) {
  const first = roots[0] ?? "";
  const [path, setPath] = useState(first ? first.replace(/[\\/]*$/, "") + separator(first) : "");
  const [writable, setWritable] = useState(false);
  return (
    <FormDialog
      title="Open a folder to queries"
      lead="Queries of users with the files grant may then read the files in it and its sub-folders."
      action="Open"
      valid={path.trim() !== ""}
      onClose={onClose}
      onSubmit={() => onSubmit(path.trim(), writable)}
    >
      <label className="field">
        <span>Folder on the server</span>
        <input className="input" value={path} onChange={(e) => setPath(e.target.value)} required spellCheck={false} autoCapitalize="off" autoFocus />
      </label>
      <p className="schema-note">
        It must exist and lie under {roots.length === 1 ? "the folder root" : "one of the folder roots"} the server's configuration
        names: {roots.join(", ")}.
      </p>
      <label className="check" title="Without it, queries may read but change nothing there.">
        <input type="checkbox" checked={writable} onChange={(e) => setWritable(e.target.checked)} />
        Let queries write here too
      </label>
      {writable && (
        <p className="schema-note">
          Queries may then create, change, move and delete files there, at once, with no undo. Choose a folder meant
          for exports, not one the server or other programs rely on.
        </p>
      )}
    </FormDialog>
  );
}

/** The numbers the picker offers besides the default; the server's own
 * most and the number in force are added when they are not among them. */
const CORE_CHOICES = [1, 2, 4, 8, 16, 32, 64];

/** The limit administrators set while the server runs: the most threads
 * one query may use (protocol 1.17, decision `kept-limits`). */
function Limits({ state, busy, onSet }: { state: LimitsState; busy: boolean; onSet(cores: number | undefined): void }) {
  const cores = (n: number) => `${n} ${n === 1 ? "core" : "cores"}`;
  const configured = state.configuredQueryCores;
  const kept = state.keptQueryCores;
  const numbers = [...new Set([...CORE_CHOICES.filter((n) => n <= state.mostQueryCores), ...(kept ? [kept] : [])])].sort((a, b) => a - b);
  const options = [{ value: 0, label: `Default (${state.defaultQueryCores})` }, ...numbers.map((n) => ({ value: n, label: String(n) }))];
  return (
    <div className="settings">
      <header className="page-intro">
        <h1 className="section-title">Limits</h1>
        <p>What one query or stylesheet may take on this server. The change holds for everyone, and the server keeps it when it restarts.</p>
      </header>

      <section className="settings-group" aria-labelledby="limits-queries">
        <h2 id="limits-queries" className="settings-label">
          Queries
        </h2>
        <div className="settings-card">
          <div className="settings-row">
            <Icon name="server" size={16} />
            <span className="text">
              <span className="title">Cores one query may use</span>
              <span className="detail">
                {configured
                  ? `${cores(configured)}, set in the server's configuration (query_cores in urdr.toml, or --max-query-cores). It can only be changed there.`
                  : `Now ${cores(state.queryCores)}. A long loop runs on that many at most; the result is the same for every number. A tab can ask for fewer with its Cores picker, never for more.`}
              </span>
            </span>
            {configured ? (
              <span className="detail" aria-label="Cores one query may use">
                {configured}
              </span>
            ) : (
              <Select small label="Cores one query may use" value={kept ?? 0} options={options} onChange={(n) => !busy && onSet(n || undefined)} />
            )}
          </div>
          {configured && kept && (
            <div className="settings-row">
              <Icon name="history" size={16} />
              <span className="text">
                <span className="title">Number set in Studio: {kept}</span>
                <span className="detail">It is kept, and holds once the server's configuration names none.</span>
              </span>
              <button type="button" className="btn small" disabled={busy} onClick={() => onSet(undefined)}>
                Forget it
              </button>
            </div>
          )}
        </div>
        <p className="settings-foot">
          Queries already running keep the number they started with. This does not change how much memory all queries together may
          hold: the cores they share are set in the server's configuration.
        </p>
      </section>
    </div>
  );
}

/** The folders and hosts open to queries (protocol 1.15, work package P1-21). */
function Openings({
  state,
  busy,
  onWritable,
  onCloseFolder,
  onCloseHost,
}: {
  state: SandboxState;
  busy: boolean;
  onWritable(path: string, writable: boolean): void;
  onCloseFolder(path: string): void;
  onCloseHost(host: string): void;
}) {
  const folders = [
    ...state.fixedFolders.map((f) => ({ ...f, fixed: true })),
    ...state.addedFolders.map((f) => ({ ...f, fixed: false })),
  ];
  const hosts = [
    ...state.fixedHosts.map((host) => ({ host, fixed: true })),
    ...state.addedHosts.map((host) => ({ host, fixed: false })),
  ];
  const fixedTitle = (flag: string) => `Change it in urdr.toml or with ${flag}`;
  return (
    <div className="table-wrap">
      <p className="schema-note">
        A query can reach only the folders and hosts listed here, and only for users who hold the files or network grant
        (Users, Server rights). Folders open read only unless writing is allowed. The server's own data and keys are never
        reachable.
      </p>
      <h2 className="section-subtitle">Folders</h2>
      <table className="table" aria-label="Open folders">
        <thead>
          <tr>
            <th>Folder</th>
            <th>Queries may</th>
            <th>Set in</th>
            <th aria-label="Actions" />
          </tr>
        </thead>
        <tbody>
          {folders.map((f) => (
            <tr key={f.path}>
              <td>
                <span className="cell-name">
                  <Icon name="folder" size={15} />
                  <span>{f.path}</span>
                </span>
              </td>
              <td>{f.writable ? "Read and write" : "Read"}</td>
              <td title={f.fixed ? fixedTitle(f.writable ? "--allow-folder-write" : "--allow-folder") : undefined}>
                {f.fixed ? "Server configuration" : "Studio"}
              </td>
              <td>
                {!f.fixed && (
                  <span className="row-actions">
                    <button type="button" className="btn compact" disabled={busy} onClick={() => onWritable(f.path, !f.writable)}>
                      {f.writable ? "Make read only" : "Allow writing"}
                    </button>
                    <button
                      type="button"
                      className="btn ghost icon tiny"
                      aria-label={`Close ${f.path}`}
                      title="Close folder"
                      onClick={() => onCloseFolder(f.path)}
                    >
                      <Icon name="x" size={14} />
                    </button>
                  </span>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {folders.length === 0 && <div className="placeholder">No folder is open, so queries read no files.</div>}
      <p className="schema-note">
        {state.folderRoots.length > 0
          ? `Folders may be opened under ${state.folderRoots.join(", ")}.`
          : "The server's configuration names no folder root, so no folder can be opened here. Start the server with --allow-folder-root DIR (folder_roots under [sandbox] in urdr.toml) to choose where."}
      </p>
      <h2 className="section-subtitle">Hosts</h2>
      <table className="table" aria-label="Open hosts">
        <thead>
          <tr>
            <th>Host</th>
            <th>Set in</th>
            <th aria-label="Actions" />
          </tr>
        </thead>
        <tbody>
          {hosts.map(({ host, fixed }) => (
            <tr key={host}>
              <td>
                <span className="cell-name">
                  <Icon name="globe" size={15} />
                  <span>{host}</span>
                </span>
              </td>
              <td title={fixed ? fixedTitle("--allow-host") : undefined}>{fixed ? "Server configuration" : "Studio"}</td>
              <td>
                {!fixed && (
                  <span className="row-actions">
                    <button
                      type="button"
                      className="btn ghost icon tiny"
                      aria-label={`Close ${host}`}
                      title="Close host"
                      onClick={() => onCloseHost(host)}
                    >
                      <Icon name="x" size={14} />
                    </button>
                  </span>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {hosts.length === 0 && <div className="placeholder">No host is open, so queries fetch nothing from the web.</div>}
    </div>
  );
}
