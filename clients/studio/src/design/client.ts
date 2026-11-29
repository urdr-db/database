// The stand-in server of design mode (`npm run design`, decision
// `studio-design-mode`): an object that answers the `Client` methods
// Studio calls with the sample data in `./fixtures.ts`, kept in memory, so
// every screen can be seen and restyled without building or running the
// Rust server. It is not Urdr: queries are not evaluated, only answered
// with plausible items, and permissions are checked only roughly. The e2e
// tests against the real server stay the judge of behaviour.
//
// Only design-mode builds import this module (`src/lib/session.ts`), so
// it never reaches a production bundle.
import {
  ResultItem,
  UrdrError,
  W3C_ERRORS,
  URDR_ERRORS,
  type BackupFile,
  type BackupInfo,
  type Client,
  type CollectionIndexes,
  type FullTextIndex,
  type Grant,
  type GrantHolder,
  type ImportReport,
  type Listing,
  type Privileges,
  type QueryOptions,
  type QuerySummary,
  type RangeIndex,
  type Retrieved,
  type SchemaOutline,
  type ServerLog,
  type ServerLogEntry,
  type ServerMetrics,
  type TransformDocument,
  type TransformResult,
  type ValidationReport,
} from "@urdr/client";
import { BACKUPS, DOCUMENTS, EMPTY_COLLECTIONS, grantsOf, INDEXES, LANGS, LETTER_OUTLINE, PLAN, ROLES, SANDBOX, SCHEMAS, serverLog, USERS } from "./fixtures";

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/** How long the stand-in takes to answer, so loading states show briefly. */
const LATENCY_MS = 120;
const wait = (ms = LATENCY_MS) => new Promise((r) => setTimeout(r, ms));

interface Stored {
  text: string;
  binary: boolean;
  created: Date;
  changed: Date;
  version: number;
}

const urdrError = (local: string, message: string) => new UrdrError(URDR_ERRORS, "urdr", local, message, undefined, false);

const clone = <T>(v: T): T => structuredClone(v);

/** The stand-in for one logged-in user. */
class DesignServer {
  /** As the real client's handshake: what the server is and speaks. */
  readonly welcome = {
    serverVersion: "design stand-in",
    version: { major: 1, minor: 17 },
    languages: ["XQUERY31", "XPATH31", "XQUF30", "XSLT30"],
    authMechanisms: [],
    maxFrameSize: 0,
  };
  readonly supportsUpdates = true;

  private docs = new Map<string, Map<string, Stored>>();
  private collections = new Map<string, Set<string>>();
  private users = clone(USERS);
  private roles = clone(ROLES);
  private indexes = clone(INDEXES);
  private backups = clone(BACKUPS);
  private schemas = clone(SCHEMAS);
  private sandbox = clone(SANDBOX);
  private log: ServerLogEntry[] = serverLog();
  private started = Date.now();
  private requestCount = 0;

  constructor(readonly user: string) {
    const created = new Date(Date.now() - 20 * 24 * 60 * 60 * 1000);
    for (const [db, files] of Object.entries(DOCUMENTS)) {
      const m = new Map<string, Stored>();
      const cols = new Set<string>(EMPTY_COLLECTIONS[db] ?? []);
      for (const [path, text] of Object.entries(files)) {
        m.set(path, { text, binary: !path.endsWith(".xml"), created, changed: created, version: 1 });
        const parts = path.split("/");
        for (let i = 1; i < parts.length; i++) cols.add(parts.slice(0, i).join("/"));
      }
      this.docs.set(db, m);
      this.collections.set(db, cols);
    }
  }

  // ---- helpers ----

  private record(request: string, extra: Partial<ServerLogEntry> = {}): void {
    this.requestCount++;
    const id = (this.log[this.log.length - 1]?.id ?? 0) + 1;
    this.log.push({
      id,
      started: new Date(),
      session: "s-design",
      user: this.user,
      address: "127.0.0.1",
      request,
      database: "",
      path: "",
      detail: "",
      query: "",
      explain: false,
      outcome: "ok",
      ms: LATENCY_MS,
      items: 0,
      transport: "ratatoskr",
      ...extra,
    });
  }

  private isAdmin(): boolean {
    return grantsOf(this.user).roles.includes("admin");
  }

  private db(name: string): Map<string, Stored> {
    const d = this.docs.get(name);
    if (!d) throw urdrError("RES0002", `database ${name} does not exist`);
    return d;
  }

  private doc(database: string, path: string): Stored {
    const d = this.db(database).get(path.replace(/^\/+/, ""));
    if (!d) throw urdrError("RES0001", `document ${database}/${path} does not exist`);
    return d;
  }

  private store(database: string, path: string, content: string | Uint8Array, binary: boolean): string {
    const d = this.db(database);
    const p = path.replace(/^\/+/, "");
    const text = typeof content === "string" ? content : decoder.decode(content);
    if (!binary && !/^\s*</.test(text)) throw urdrError("DOC0001", "the document is not well-formed: it does not start with markup");
    const old = d.get(p);
    const now = new Date();
    const version = (old?.version ?? 0) + 1;
    d.set(p, { text, binary, created: old?.created ?? now, changed: now, version });
    const parts = p.split("/");
    for (let i = 1; i < parts.length; i++) this.collections.get(database)!.add(parts.slice(0, i).join("/"));
    this.record(binary ? "StoreBinary" : "StoreDocument", { database, path: p });
    return `v${version}`;
  }

  /** The documents of `ref`: a database, or a database/collection path. */
  private documentsUnder(ref: string): [string, Stored][] {
    const [database, ...rest] = ref.replace(/^\/+/, "").split("/");
    const prefix = rest.filter(Boolean).join("/");
    const d = this.docs.get(database ?? "");
    if (!d) return [];
    return [...d].filter(([p, s]) => !s.binary && (prefix === "" || p === prefix || p.startsWith(`${prefix}/`)));
  }

  // ---- databases and collections ----

  async listDatabases(): Promise<string[]> {
    await wait();
    this.record("ListDatabases");
    // As the server does: only the databases the user may read.
    const { grants } = grantsOf(this.user);
    const readable = (d: string) => this.isAdmin() || grants.some((g) => "database" in g && g.database === d);
    return [...this.docs.keys()].filter(readable).sort();
  }

  async listCollection(database: string, path = ""): Promise<Listing> {
    await wait();
    const d = this.db(database);
    const base = path.replace(/^\/+|\/+$/g, "");
    const inside = (p: string) => (base ? p.startsWith(`${base}/`) : true);
    const rest = (p: string) => (base ? p.slice(base.length + 1) : p);
    const collections = [...this.collections.get(database)!].filter((c) => inside(c) && !rest(c).includes("/")).sort();
    const resources = [...d]
      .filter(([p]) => inside(p) && !rest(p).includes("/"))
      .map(([p, s]) => ({ name: rest(p), kind: s.binary ? ("binary" as const) : ("xml" as const), size: encoder.encode(s.text).length, created: s.created, changed: s.changed, version: `v${s.version}` }))
      .sort((a, b) => a.name.localeCompare(b.name));
    this.record("ListCollection", { database, path: base });
    return { collections, resources };
  }

  async createDatabase(name: string): Promise<void> {
    await wait();
    if (this.docs.has(name)) throw urdrError("RES0003", `database ${name} already exists`);
    this.docs.set(name, new Map());
    this.collections.set(name, new Set());
    this.record("CreateDatabase", { database: name });
  }

  async dropDatabase(name: string): Promise<void> {
    await wait();
    this.db(name);
    this.docs.delete(name);
    this.collections.delete(name);
    this.record("DropDatabase", { database: name });
  }

  async compactDatabase(name: string): Promise<{ bytesBefore: bigint; bytesAfter: bigint }> {
    await wait(600);
    this.db(name);
    this.record("CompactDatabase", { database: name });
    return { bytesBefore: 6_590_104n, bytesAfter: 4_102_656n };
  }

  async createCollection(database: string, path: string): Promise<void> {
    await wait();
    this.db(database);
    const parts = path.replace(/^\/+|\/+$/g, "").split("/");
    for (let i = 1; i <= parts.length; i++) this.collections.get(database)!.add(parts.slice(0, i).join("/"));
    this.record("CreateCollection", { database, path });
  }

  async dropCollection(database: string, path: string): Promise<void> {
    await wait();
    const d = this.db(database);
    const p = path.replace(/^\/+|\/+$/g, "");
    for (const k of [...d.keys()]) if (k.startsWith(`${p}/`)) d.delete(k);
    const cols = this.collections.get(database)!;
    for (const c of [...cols]) if (c === p || c.startsWith(`${p}/`)) cols.delete(c);
    this.record("DropCollection", { database, path: p });
  }

  // ---- documents ----

  async storeDocument(database: string, path: string, content: string | Uint8Array): Promise<string> {
    await wait();
    return this.store(database, path, content, false);
  }

  async storeBinary(database: string, path: string, content: string | Uint8Array): Promise<string> {
    await wait();
    return this.store(database, path, content, true);
  }

  async retrieve(database: string, path: string): Promise<Retrieved> {
    await wait();
    const s = this.doc(database, path);
    this.record("Retrieve", { database, path });
    return { data: encoder.encode(s.text), version: `v${s.version}`, kind: s.binary ? "binary" : "xml" };
  }

  async retrieveDocument(database: string, path: string): Promise<Uint8Array> {
    return (await this.retrieve(database, path)).data;
  }

  async retrieveDocumentVersioned(database: string, path: string): Promise<{ data: Uint8Array; version: string }> {
    const r = await this.retrieve(database, path);
    return { data: r.data, version: r.version };
  }

  async retrieveDocumentText(database: string, path: string): Promise<string> {
    return decoder.decode(await this.retrieveDocument(database, path));
  }

  async retrieveDocumentTextVersioned(database: string, path: string): Promise<{ text: string; version: string }> {
    const r = await this.retrieve(database, path);
    return { text: decoder.decode(r.data), version: r.version };
  }

  async deleteDocument(database: string, path: string): Promise<void> {
    await wait();
    this.doc(database, path);
    this.db(database).delete(path.replace(/^\/+/, ""));
    this.record("DeleteDocument", { database, path });
  }

  async importFiles(database: string, collection: string, entries: Iterable<{ path: string; kind?: string; read?: () => Promise<Uint8Array> }>): Promise<ImportReport> {
    let stored = 0;
    let bytes = 0;
    for (const e of entries) {
      if (e.kind === "folder") this.collections.get(database)?.add([collection, e.path].filter(Boolean).join("/"));
      if (e.kind === "skip" || e.kind === "folder" || !e.read) continue;
      const data = await e.read();
      this.store(database, [collection, e.path].filter(Boolean).join("/"), data, !e.path.endsWith(".xml"));
      stored++;
      bytes += data.length;
    }
    return { stored, bytes, collections: 0, skipped: [], failed: [] } as unknown as ImportReport;
  }

  // ---- schemas ----

  async validate(database: string, path: string, content: string | Uint8Array): Promise<ValidationReport> {
    await wait();
    const text = typeof content === "string" ? content : decoder.decode(content);
    if (!/^\s*</.test(text)) throw urdrError("DOC0001", "the document is not well-formed");
    const named = /<\?xml-model\s+href="([^"]+)"/.exec(text)?.[1];
    this.record("Validate", { database, path });
    if (!named) return { status: "no-schema", schemas: [], issues: [], note: "the document names no schema", languages: [], httpSchemas: [] };
    // The sample letter's schema wants a dateline in every opener.
    const issues: object[] = text.includes("<opener>") && !text.includes("<dateline>") ? [{ severity: "error", message: "element opener is missing dateline", line: 1, column: 1 }] : [];
    // And an xml:lang the outline does not list, named by its path as
    // the server names it.
    for (const { path, value } of langAttributes(text)) {
      if (!LANGS.includes(value)) issues.push({ severity: "error", message: `the value '${value}' of attribute 'xml:lang' is not valid`, path, constraint: "", language: "relax-ng" });
    }
    return {
      status: issues.length ? "invalid" : "valid",
      schemas: [named],
      issues,
      note: "",
      languages: ["relax-ng"],
      httpSchemas: [],
    } as unknown as ValidationReport;
  }

  async describeSchema(_database: string, _path: string, content: string | Uint8Array): Promise<SchemaOutline> {
    await wait();
    const text = typeof content === "string" ? content : decoder.decode(content);
    // The sample letters name the stand-in's one outlined schema.
    if (text.includes('href="/schemas/letter.rng"')) return clone(LETTER_OUTLINE);
    return { found: false, schemas: [], elements: [], note: "the design stand-in describes no schemas", httpSchemas: [] };
  }

  async listSchemas() {
    await wait();
    return clone(this.schemas);
  }

  async addSchemaSite(site: string) {
    await wait();
    this.schemas.addedSites.push(site);
    return clone(this.schemas);
  }

  async removeSchemaSite(site: string) {
    await wait();
    this.schemas.addedSites = this.schemas.addedSites.filter((s) => s !== site);
    return clone(this.schemas);
  }

  async refreshSchemas() {
    await wait(400);
    for (const c of this.schemas.copies) c.fetched = new Date();
    return clone(this.schemas);
  }

  async forgetSchemas(urls: string[]) {
    await wait();
    this.schemas.copies = this.schemas.copies.filter((c) => !urls.includes(c.url));
    return clone(this.schemas);
  }

  // ---- limits ----

  private keptCores: number | undefined;

  private limitsState() {
    return { queryCores: this.keptCores ?? 4, keptQueryCores: this.keptCores, defaultQueryCores: 4, mostQueryCores: 64 };
  }

  async limits() {
    await wait();
    return this.limitsState();
  }

  async setQueryCores(cores: number) {
    await wait();
    if (!Number.isInteger(cores) || cores < 1 || cores > 64) throw new Error(`a query may use at most 64 threads, not ${cores}`);
    this.keptCores = cores;
    return this.limitsState();
  }

  async forgetQueryCores() {
    await wait();
    this.keptCores = undefined;
    return this.limitsState();
  }

  // ---- folders and hosts ----

  async listSandbox() {
    await wait();
    return clone(this.sandbox);
  }

  async openFolder(path: string, writable = false) {
    await wait();
    if (!this.sandbox.folderRoots.some((r) => path.startsWith(`${r}/`))) {
      throw new Error(`${path} lies outside every folder root; the server's configuration names them with --allow-folder-root`);
    }
    this.sandbox.addedFolders = [...this.sandbox.addedFolders.filter((f) => f.path !== path), { path, writable }];
    return clone(this.sandbox);
  }

  async closeFolder(path: string) {
    await wait();
    this.sandbox.addedFolders = this.sandbox.addedFolders.filter((f) => f.path !== path);
    return clone(this.sandbox);
  }

  async openHost(host: string) {
    await wait();
    const h = host.toLowerCase();
    if (!this.sandbox.addedHosts.includes(h) && !this.sandbox.fixedHosts.includes(h)) this.sandbox.addedHosts.push(h);
    return clone(this.sandbox);
  }

  async closeHost(host: string) {
    await wait();
    this.sandbox.addedHosts = this.sandbox.addedHosts.filter((h) => h !== host.toLowerCase());
    return clone(this.sandbox);
  }

  // ---- indexes ----

  private collectionIndexes(database: string, collection: string): CollectionIndexes {
    const name = [database, collection].filter(Boolean).join("/");
    let c = this.indexes.find((i) => i.collection === name);
    if (!c) {
      c = { collection: name, valueIndex: true, valueIndexDeferred: false, fullText: [], range: [] };
      this.indexes.push(c);
    }
    return c;
  }

  async listIndexes(database: string, collection = ""): Promise<CollectionIndexes[]> {
    await wait();
    this.db(database);
    const prefix = [database, collection].filter(Boolean).join("/");
    return clone(this.indexes.filter((i) => i.collection === prefix || i.collection.startsWith(`${prefix}/`)));
  }

  async createFullTextIndex(database: string, collection: string, name: string, index: FullTextIndex): Promise<void> {
    await wait();
    this.collectionIndexes(database, collection).fullText.push({ ...index, name });
  }

  async dropFullTextIndex(database: string, collection: string, name: string): Promise<void> {
    await wait();
    const c = this.collectionIndexes(database, collection);
    c.fullText = c.fullText.filter((f) => f.name !== name);
  }

  async createRangeIndex(database: string, collection: string, name: string, index: RangeIndex): Promise<void> {
    await wait();
    this.collectionIndexes(database, collection).range.push({ ...index, name });
  }

  async dropRangeIndex(database: string, collection: string, name: string): Promise<void> {
    await wait();
    const c = this.collectionIndexes(database, collection);
    c.range = c.range.filter((f) => f.name !== name);
  }

  async setValueIndex(database: string, collection: string, on: boolean): Promise<void> {
    await wait();
    this.collectionIndexes(database, collection).valueIndex = on;
  }

  async deferValueIndex(database: string, collection: string): Promise<void> {
    await wait();
    this.collectionIndexes(database, collection).valueIndexDeferred = true;
  }

  async buildValueIndexes(database: string, collection: string): Promise<void> {
    await wait(800);
    const prefix = [database, collection].filter(Boolean).join("/");
    for (const i of this.indexes) if (i.collection.startsWith(prefix)) i.valueIndexDeferred = false;
  }

  // ---- users, roles and grants ----

  async listUsers() {
    await wait();
    return clone(this.users);
  }

  async listRoles() {
    await wait();
    return clone(this.roles);
  }

  async showPrivileges(): Promise<Privileges> {
    await wait();
    const { roles, grants } = grantsOf(this.user);
    return { user: this.user, roles, grants };
  }

  async createUser(name: string): Promise<void> {
    await wait();
    if (this.users.some((u) => u.name === name)) throw urdrError("SEC0003", `user ${name} already exists`);
    this.users.push({ name, roles: [], grants: [] });
  }

  async dropUser(name: string): Promise<void> {
    await wait();
    this.users = this.users.filter((u) => u.name !== name);
  }

  async setPassword(): Promise<void> {
    await wait();
  }

  async createRole(name: string): Promise<void> {
    await wait();
    this.roles.push({ name, grants: [] });
  }

  async dropRole(name: string): Promise<void> {
    await wait();
    this.roles = this.roles.filter((r) => r.name !== name);
    for (const u of this.users) u.roles = u.roles.filter((r) => r !== name);
  }

  async addRole(user: string, role: string): Promise<void> {
    await wait();
    const u = this.users.find((x) => x.name === user);
    if (u && !u.roles.includes(role)) u.roles.push(role);
  }

  async removeRole(user: string, role: string): Promise<void> {
    await wait();
    const u = this.users.find((x) => x.name === user);
    if (u) u.roles = u.roles.filter((r) => r !== role);
  }

  private holder(h: GrantHolder): { grants: Grant[] } | undefined {
    return "role" in h ? this.roles.find((r) => r.name === h.role) : this.users.find((u) => u.name === h.user);
  }

  async grant(h: GrantHolder, g: Grant): Promise<void> {
    await wait();
    this.holder(h)?.grants.push(g);
  }

  async revoke(h: GrantHolder, g: Grant): Promise<void> {
    await wait();
    const x = this.holder(h);
    if (x) x.grants = x.grants.filter((y) => JSON.stringify(y) !== JSON.stringify(g));
  }

  // ---- login tokens ----

  async createToken() {
    await wait(20);
    return { token: "design-token", expiresInSeconds: 3600 };
  }

  async revokeToken(): Promise<void> {
    await wait(20);
  }

  // ---- backups ----

  async backupDatabase(name: string): Promise<BackupInfo> {
    await wait(700);
    this.db(name);
    const b: BackupInfo = { database: name, id: new Date().toISOString().replace(/[-:]|\.\d+/g, ""), created: new Date(), records: 1_000 + this.db(name).size * 40, bytes: 120_000 + this.db(name).size * 4_096 };
    this.backups.push(b);
    return clone(b);
  }

  async listBackups(database?: string): Promise<BackupInfo[]> {
    await wait();
    return clone(this.backups.filter((b) => !database || b.database === database));
  }

  async restoreDatabase(database: string, id: string, name: string): Promise<void> {
    await wait(700);
    if (!this.backups.some((b) => b.database === database && b.id === id)) throw urdrError("RES0001", `backup ${id} does not exist`);
    this.docs.set(name, new Map(this.db(database)));
    this.collections.set(name, new Set(this.collections.get(database)));
  }

  async deleteBackup(database: string, id: string): Promise<void> {
    await wait();
    this.backups = this.backups.filter((b) => !(b.database === database && b.id === id));
  }

  /** A design backup's files: its manifest and one stand-in database file. */
  private backupBytes(database: string, id: string): Map<string, Uint8Array> {
    const b = this.backups.find((x) => x.database === database && x.id === id);
    if (!b) throw urdrError("RES0001", `backup ${id} does not exist`);
    const manifest = encoder.encode(JSON.stringify({ created_unix_millis: b.created.getTime(), records: b.records }));
    return new Map([
      ["backup.json", manifest],
      ["database/data.urdr", new Uint8Array(Math.max(0, b.bytes - manifest.length))],
    ]);
  }

  async backupFiles(database: string, id: string): Promise<BackupFile[]> {
    await wait();
    return [...this.backupBytes(database, id)].map(([path, data]) => ({ path, size: data.length }));
  }

  async readBackupFile(database: string, id: string, path: string, offset: number, length: number): Promise<Uint8Array> {
    await wait(5);
    const data = this.backupBytes(database, id).get(path);
    if (!data) throw urdrError("RES0001", `${path} is not a file of backup ${id}`);
    return data.slice(offset, offset + length);
  }

  private uploads = new Map<string, Map<string, Uint8Array[]>>();

  async startBackupUpload(_database: string): Promise<string> {
    await wait();
    const token = Math.random().toString(16).slice(2).padEnd(32, "0");
    this.uploads.set(token, new Map());
    return token;
  }

  async writeBackupUpload(_database: string, upload: string, path: string, _offset: number, data: Uint8Array): Promise<void> {
    await wait(5);
    const files = this.uploads.get(upload);
    if (!files) throw urdrError("RES0001", "no such upload");
    files.set(path, [...(files.get(path) ?? []), data.slice()]);
  }

  async finishBackupUpload(database: string, upload: string, files: BackupFile[]): Promise<BackupInfo> {
    await wait(300);
    const got = this.uploads.get(upload);
    this.uploads.delete(upload);
    const manifest = got?.get("backup.json");
    if (!manifest) throw urdrError("RES0003", "the upload holds no backup.json");
    const json = JSON.parse(decoder.decode(manifest.length === 1 ? manifest[0] : new Uint8Array(manifest.flatMap((p) => [...p])))) as { created_unix_millis?: number; records?: number };
    const created = new Date(json.created_unix_millis ?? Date.now());
    const base = created.toISOString().replace(/[-:]|\.\d+/g, "");
    let id = base;
    for (let n = 2; this.backups.some((b) => b.database === database && b.id === id); n++) id = `${base}-${n}`;
    const b: BackupInfo = { database, id, created, records: json.records ?? 0, bytes: files.reduce((n, f) => n + f.size, 0) };
    this.backups.push(b);
    return clone(b);
  }

  async cancelBackupUpload(_database: string, upload: string): Promise<void> {
    await wait();
    this.uploads.delete(upload);
  }

  // ---- server log and metrics ----

  async readServerLog(after = 0, limit = 0): Promise<ServerLog> {
    await wait(40);
    if (!this.isAdmin()) throw urdrError("PERM0001", `${this.user} may not read the server log`);
    const entries = this.log.filter((e) => e.id > after);
    return { entries: clone(limit ? entries.slice(-limit) : entries), lastId: this.log[this.log.length - 1]?.id ?? 0 };
  }

  async readMetrics(): Promise<ServerMetrics> {
    await wait(40);
    if (!this.isAdmin()) throw urdrError("PERM0001", `${this.user} may not read the metrics`);
    const n = this.requestCount;
    const req = (request: string, count: number, error = 0) => ({ request, count, ok: count - error, error, cancelled: 0, disconnected: 0, totalMs: count * 9.5, buckets: [Math.floor(count * 0.6), Math.floor(count * 0.3), count - Math.floor(count * 0.6) - Math.floor(count * 0.3), 0] });
    return {
      read: new Date(),
      serverVersion: this.welcome.serverVersion,
      uptimeMs: Date.now() - this.started + 3 * 60 * 60 * 1000,
      connections: [
        { transport: "ratatoskr", open: 1, total: 14 },
        { transport: "http", open: 2, total: 230 + n },
      ],
      bucketBoundsMs: [5, 50, 500],
      requests: [req("Login", 18, 2), req("Execute", 120 + n, 7), req("ListCollection", 64 + n), req("StoreDocument", 22, 1)],
      httpStatuses: [
        { status: 200, count: 212 },
        { status: 401, count: 9 },
        { status: 404, count: 3 },
      ],
      http: { count: 224, totalMs: 1830, buckets: [150, 60, 13, 1] },
      databases: [...this.docs].map(([database, d]) => ({ database, bytes: 65_536 + [...d.values()].reduce((s, x) => s + x.text.length * 12, 0) })),
    };
  }

  // ---- queries ----

  /** A syntax error where the brackets or quotes stop matching, as the
   * real server would mark it. */
  private syntaxError(query: string): UrdrError | undefined {
    const stack: string[] = [];
    const pairs: Record<string, string> = { ")": "(", "]": "[", "}": "{" };
    let quote = "";
    let line = 1;
    let column = 0;
    let comment = 0;
    for (let i = 0; i < query.length; i++) {
      const c = query[i]!;
      column++;
      if (c === "\n") {
        line++;
        column = 0;
      }
      // Comments nest; the second character of "(:" and ":)" is skipped so
      // the closing ")" is not taken for a bracket.
      if (comment) {
        if (c === ":" && query[i + 1] === ")") {
          comment--;
          i++;
          column++;
        } else if (c === "(" && query[i + 1] === ":") {
          comment++;
          i++;
          column++;
        }
        continue;
      }
      if (quote) {
        if (c === quote) quote = "";
        continue;
      }
      if (c === "(" && query[i + 1] === ":") {
        comment = 1;
        i++;
        column++;
        continue;
      }
      if (c === '"' || c === "'") quote = c;
      else if (c === "(" || c === "[" || c === "{") stack.push(c);
      else if (pairs[c]) {
        if (stack.pop() !== pairs[c]) return new UrdrError(W3C_ERRORS, "err", "XPST0003", `unexpected "${c}"`, { moduleUri: "", startLine: line, startColumn: column, endLine: line, endColumn: column + 1 }, false);
      }
    }
    if (quote || stack.length) {
      const lines = query.split("\n");
      const last = lines.length;
      const end = (lines[last - 1]?.length ?? 0) + 1;
      return new UrdrError(W3C_ERRORS, "err", "XPST0003", quote ? "the string literal is not closed" : `expected "${{ "(": ")", "[": "]", "{": "}" }[stack[stack.length - 1]!]}" before the end of the query`, { moduleUri: "", startLine: last, startColumn: Math.max(1, end - 1), endLine: last, endColumn: end }, false);
    }
    return undefined;
  }

  /** Plausible items for a query the stand-in cannot evaluate. */
  private answer(query: string, options: QueryOptions): ResultItem[] {
    const item = (kind: ConstructorParameters<typeof ResultItem>[0], text: string, type?: string) => new ResultItem(kind, type, encoder.encode(text));
    if (/^\s*$/.test(query.replace(/\(:[\s\S]*?:\)/g, ""))) return [];
    if (/\berror\s*\(/.test(query)) throw new UrdrError(W3C_ERRORS, "err", "FOER0000", "the query called fn:error", undefined, false);
    const ref = /(?:collection|doc)\(\s*["']([^"']+)["']\s*\)/.exec(query)?.[1] ?? (options.context ? `${options.context.database}/${options.context.path}` : undefined);
    const docs = ref ? this.documentsUnder(ref) : [];
    if (/^\s*count\s*\(/.test(query)) return [item("atomic", String(docs.length || 3), "xs:integer")];
    if (/\/\/title\b|\/title\b/.test(query) && docs.length) {
      return docs.flatMap(([, s]) => (/<title>[^<]*<\/title>/.exec(s.text)?.[0] ? [item("element", /<title>[^<]*<\/title>/.exec(s.text)![0])] : []));
    }
    if (docs.length) return docs.map(([, s]) => item("element", s.text.replace(/^<\?xml-model[^>]*\?>\s*/, "").trim()));
    if (/^\s*["']/.test(query)) return [item("atomic", query.trim().slice(1, -1), "xs:string")];
    if (/^\s*-?\d+\s*$/.test(query)) return [item("atomic", query.trim(), "xs:integer")];
    if (/^\s*map\s*\{/.test(query)) return [item("map", 'map{"answer":42,"source":"design stand-in"}')];
    return [
      item("atomic", "This is the design stand-in: queries are not evaluated.", "xs:string"),
      item("atomic", "42", "xs:integer"),
      item("element", '<book id="b1" year="1937">\n  <title>The Hobbit</title>\n</book>'),
      item("attribute", 'year="1937"'),
    ];
  }

  async *stream(query: string, options: QueryOptions = {}): AsyncGenerator<ResultItem, QuerySummary> {
    const started = performance.now();
    await wait(250);
    if (options.signal?.aborted) throw options.signal.reason;
    const bad = this.syntaxError(query);
    if (bad) {
      this.record("Execute", { query, outcome: "error", code: bad.code, error: bad.message });
      throw bad;
    }
    const items = this.answer(query, options);
    for (const i of items) {
      if (options.signal?.aborted) throw options.signal.reason;
      await wait(15);
      yield i;
    }
    const changed = /\b(insert|delete|replace|rename)\s+(node|nodes|value)\b/.test(query) ? 1 : 0;
    this.record("Execute", { query, items: items.length });
    return { itemCount: items.length, elapsedMicros: Math.round((performance.now() - started) * 1000), documentsChanged: changed };
  }

  async query(query: string, options: QueryOptions = {}) {
    const items: ResultItem[] = [];
    const gen = this.stream(query, options);
    for (;;) {
      const r = await gen.next();
      if (r.done) return { ...r.value, items };
      items.push(r.value);
    }
  }

  async queryJson(query: string, options: QueryOptions = {}): Promise<unknown[]> {
    const r = await this.query(query, options);
    return r.items.map((i) => (i.kind === "atomic" ? i.text() : { xml: i.text() }));
  }

  async explain(query: string, options: QueryOptions = {}): Promise<string> {
    await wait(80);
    if (options.signal?.aborted) throw options.signal.reason;
    const bad = this.syntaxError(query);
    if (bad) throw bad;
    return PLAN;
  }

  async transform(stylesheet: TransformDocument): Promise<TransformResult[]> {
    await wait(300);
    const name = stylesheet.path ?? "the stylesheet";
    const html = `<!DOCTYPE html>\n<html><body><h1>Design stand-in</h1><p>${name} was not run: this is sample output.</p></body></html>\n`;
    const data = encoder.encode(html);
    return [{ href: "", method: "html", mediaType: "text/html", encoding: "UTF-8", data, text: () => html }];
  }

  async begin(database: string) {
    this.db(database);
    await wait(40);
    const self = this;
    return {
      database,
      query: (q: string, o: QueryOptions = {}) => self.query(q, o),
      stream: (q: string, o: QueryOptions = {}) => self.stream(q, o),
      queryJson: (q: string, o: QueryOptions = {}) => self.queryJson(q, o),
      storeDocument: (p: string, c: string | Uint8Array) => self.storeDocument(database, p, c),
      storeBinary: (p: string, c: string | Uint8Array) => self.storeBinary(database, p, c),
      retrieve: (p: string) => self.retrieve(database, p),
      retrieveDocument: (p: string) => self.retrieveDocument(database, p),
      retrieveDocumentVersioned: (p: string) => self.retrieveDocumentVersioned(database, p),
      retrieveDocumentText: (p: string) => self.retrieveDocumentText(database, p),
      deleteDocument: (p: string) => self.deleteDocument(database, p),
      commit: () => wait(60),
      rollback: () => wait(30),
    };
  }

  close(): void {
    // Nothing to close.
  }
}

/**
 * A stand-in `Client` logged in as `user`: `admin` may do everything,
 * `editor`, `reader` and `guest` what the sample roles give them, and any
 * other name what `reader` may. A method the stand-in does not have
 * rejects, saying so, rather than pretending.
 */
export function designClient(user: string): Client {
  const server = new DesignServer(user);
  return new Proxy(server, {
    get(target, prop, receiver) {
      if (prop in target || typeof prop !== "string" || prop === "then") return Reflect.get(target, prop, receiver) as unknown;
      return () => Promise.reject(new Error(`the design stand-in has no ${prop}: add it to src/design/client.ts`));
    },
  }) as unknown as Client;
}

/** The xml:lang attributes in `text`, each with its path as validators
 * give it (`/TEI[1]/text[1]/@xml:lang`). */
function langAttributes(text: string): { path: string; value: string }[] {
  const found: { path: string; value: string }[] = [];
  const stack: { name: string; counts: Map<string, number> }[] = [{ name: "", counts: new Map() }];
  for (const m of text.matchAll(/<(\/?)([A-Za-z_][\w.:-]*)([^>]*?)(\/?)>/g)) {
    const [, close, name, rest, empty] = m;
    if (close) {
      stack.pop();
      continue;
    }
    const counts = stack[stack.length - 1]!.counts;
    const n = (counts.get(name!) ?? 0) + 1;
    counts.set(name!, n);
    const path = [...stack.slice(1).map((s) => s.name), `${name}[${n}]`].join("/");
    const lang = /xml:lang="([^"]*)"/.exec(rest!);
    if (lang) found.push({ path: `/${path}/@xml:lang`, value: lang[1]! });
    if (!empty) stack.push({ name: `${name}[${n}]`, counts: new Map() });
  }
  return found;
}
