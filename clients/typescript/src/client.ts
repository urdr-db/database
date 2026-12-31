/**
 * The Urdr client, independent of how bytes travel. Node's TLS transport is
 * in `node.ts`; a browser WebSocket transport comes later.
 */
import { create } from "@bufbuild/protobuf";
import type { MessageInitShape } from "@bufbuild/protobuf";
import {
  DEFAULT_MAX_FRAME_SIZE,
  HANDSHAKE_MAX_FRAME_SIZE,
  MESSAGE_SCHEMAS,
  PROTOCOL_VERSION,
  BINARY_STORE_MINOR,
  CONDITIONAL_STORE_MINOR,
  DESCRIBE_SCHEMA_MINOR,
  TRANSACTIONS_MINOR,
  METRICS_MINOR,
  SCHEMAS_MINOR,
  LIMITS_MINOR,
  BACKUP_TRANSFER_MINOR,
  CHECK_INDEXES_MINOR,
  LIST_IN_TRANSACTION_MINOR,
  SANDBOX_MINOR,
  TOKENS_MINOR,
  INDEX_ADMIN_MINOR,
  FULLTEXT_LEMMAS_MINOR,
  TRANSFORM_MINOR,
  VALIDATE_MINOR,
  ProtocolError,
  decodeFrame,
  encodeFrame,
  v1,
  type Frame,
  type MessageFrameType,
} from "./frame.js";
import { ConnectTimeoutError, ConnectionClosedError, UrdrError } from "./errors.js";
import { SCRAM_SHA_256, SCRAM_SHA_256_PLUS, ScramClient, scramCredential } from "./scram.js";
import { importEntries, type ImportEntry, type ImportOptions, type ImportReport } from "./import.js";
import { variableName } from "./names.js";

export const CLIENT_NAME = "@urdr/client";
export const CLIENT_VERSION = "0.7.2-alpha.1";

/** A byte stream to the server. */
export interface Transport {
  /** The TLS `tls-exporter` value (32 bytes) for channel binding, if any. */
  readonly channelBinding: Uint8Array | undefined;
  write(bytes: Uint8Array): void;
  close(): void;
  /** Registers the receivers; called once, before any data flows. */
  start(onData: (bytes: Uint8Array) => void, onClose: (error?: Error) => void): void;
}

/**
 * How to log in: with the password (SCRAM), or with a login token from
 * {@link Client.createToken} or the HTTP API (decision `login-tokens`).
 * With `token` set, `password` is not used.
 */
export interface Credentials {
  username: string;
  password: string;
  /** A login token to log in with instead of the password (protocol 1.9). */
  token?: string;
  /**
   * Time limit for connecting and logging in, in milliseconds; past it
   * `connect` rejects with {@link ConnectTimeoutError}. 30 s by default
   * ({@link DEFAULT_CONNECT_TIMEOUT_MS}), as in the Rust client; 0 for no
   * limit.
   */
  connectTimeoutMs?: number;
}

/** Default time limit for connecting and logging in: 30 s. */
export const DEFAULT_CONNECT_TIMEOUT_MS = 30_000;

/**
 * Waits for `work`, the steps of connecting and logging in, within the
 * connect time limit; past it calls `giveUp` to drop the connection and
 * rejects with {@link ConnectTimeoutError}.
 */
export async function withinConnectTimeout<T>(limitMs: number | undefined, where: string, work: Promise<T>, giveUp: () => void): Promise<T> {
  const limit = limitMs ?? DEFAULT_CONNECT_TIMEOUT_MS;
  if (!(limit > 0)) return work;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => {
      giveUp();
      reject(new ConnectTimeoutError(where, limit));
    }, limit);
  });
  try {
    return await Promise.race([work, timeout]);
  } finally {
    clearTimeout(timer);
  }
}

/** A login token and how long it stays valid. */
export interface LoginToken {
  token: string;
  /** Seconds from when it was made; an hour on Urdr's server. */
  expiresInSeconds: number;
}

/** The login with a login token (spec/protocol §3). */
const TOKEN_MECHANISM = "TOKEN";

/** Output methods of Serialization 3.1. */
export type OutputMethod = "xml" | "json" | "adaptive" | "text" | "html" | "xhtml";

/** A value for an external variable: one item, or an array of items. */
export type VariableItem =
  | string
  | number
  | bigint
  | boolean
  | { xml: string }
  | { json: string }
  | { type: string; lexical: string };
export type VariableValue = VariableItem | VariableItem[];

/** A stored document, by database and path. */
export interface DocumentRef {
  database: string;
  path: string;
}

export interface QueryOptions {
  language?: "xquery" | "xpath";
  /** Language version such as `"3.1"`; the server default if omitted. */
  languageVersion?: string;
  /**
   * Output method. When omitted, the query's own `declare option
   * output:method` applies, or `xml` if it declares none.
   */
  output?: OutputMethod;
  /** Further serialization parameters, such as `{ indent: "yes" }`. */
  parameters?: Record<string, string>;
  /** External variables by name: `word`, or `Q{uri}word` for a name in a
   * namespace. */
  variables?: Record<string, VariableValue>;
  /**
   * Time limit for evaluating the query on the server, in milliseconds.
   * Without one the query runs until it is done or cancelled. A query that
   * runs out fails with `urdr:TIME0001`.
   */
  timeoutMs?: number;
  /**
   * Most threads the query runs the turns of its loops on (protocol 1.16;
   * an older server ignores it). Without it, or with 0, the server's
   * number: its cores, at most four, unless its administrator chose
   * otherwise. The server's number is the most a query gets, so this can
   * lower it, never raise it. The result is the same for every number.
   */
  cores?: number;
  /** The stored document the query starts from (`//x` searches it). */
  context?: DocumentRef;
  /** Cancels the query on the server when aborted. */
  signal?: AbortSignal;
}

/**
 * A stylesheet or source document for {@link Client.transform}: stored at
 * `path` of `database`, or `text` sent with the request as if stored there.
 */
export interface TransformDocument {
  database?: string;
  path?: string;
  text?: string | Uint8Array;
}

export interface TransformOptions {
  /** The source document; without it the stylesheet needs an initial template. */
  source?: TransformDocument;
  /** Values of the stylesheet's top-level `xsl:param`s, by name: `word`,
   * or `Q{uri}word` for a name in a namespace. */
  parameters?: Record<string, VariableValue>;
  /** The named template to call, as `main` or `Q{uri}main`. */
  initialTemplate?: string;
  /** The mode to apply templates in, as `m` or `Q{uri}m`. */
  initialMode?: string;
  /** Time limit on the server in milliseconds; `urdr:TIME0001` past it. */
  timeoutMs?: number;
  /** Most threads the transformation runs the turns of its loops on, as
   * {@link QueryOptions.cores} (protocol 1.16). */
  cores?: number;
  /** Check `xsl:assert` instructions, which are off by default (protocol 1.12). */
  assertions?: boolean;
  /**
   * Called with the text of each `xsl:message`, and of each failed
   * `xsl:assert`, as XML, in the order the stylesheet made them; also
   * before the promise rejects, so a terminating message says why
   * (protocol 1.12; an older server sends none).
   */
  onMessage?: (text: string) => void;
  /** Cancels the transformation on the server when aborted. */
  signal?: AbortSignal;
}

/** One result of a transformation. */
export interface TransformResult {
  /** The `href` of its `xsl:result-document`; `""` for the principal result. */
  href: string;
  /** The output method, such as `"html"`. */
  method: string;
  /** The media type, such as `"text/html"`. */
  mediaType: string;
  /** The character encoding of `data`, such as `"UTF-8"`. */
  encoding: string;
  /** The serialized result. */
  data: Uint8Array;
  /** The result as text (decoded as UTF-8). */
  text(): string;
}

export type ItemKind =
  | "document"
  | "element"
  | "attribute"
  | "text"
  | "comment"
  | "processing-instruction"
  | "namespace"
  | "atomic"
  | "map"
  | "array"
  | "function";

const KINDS: Record<number, ItemKind> = {
  [v1.ItemKind.DOCUMENT]: "document",
  [v1.ItemKind.ELEMENT]: "element",
  [v1.ItemKind.ATTRIBUTE]: "attribute",
  [v1.ItemKind.TEXT]: "text",
  [v1.ItemKind.COMMENT]: "comment",
  [v1.ItemKind.PROCESSING_INSTRUCTION]: "processing-instruction",
  [v1.ItemKind.NAMESPACE]: "namespace",
  [v1.ItemKind.ATOMIC]: "atomic",
  [v1.ItemKind.MAP]: "map",
  [v1.ItemKind.ARRAY]: "array",
  [v1.ItemKind.FUNCTION]: "function",
};

const OUTPUT: Record<OutputMethod, v1.OutputMethod> = {
  xml: v1.OutputMethod.XML,
  json: v1.OutputMethod.JSON,
  adaptive: v1.OutputMethod.ADAPTIVE,
  text: v1.OutputMethod.TEXT,
  html: v1.OutputMethod.HTML,
  xhtml: v1.OutputMethod.XHTML,
};

const utf8 = new TextDecoder();

/** One result item, serialized with the requested output method. */
export class ResultItem {
  constructor(
    readonly kind: ItemKind | "unknown",
    /** For atomic values, the type such as `xs:integer`. */
    readonly typeName: string | undefined,
    readonly data: Uint8Array,
  ) {}

  /** The serialized item as text (UTF-8). */
  text(): string {
    return utf8.decode(this.data);
  }

  /** The item parsed as JSON; use with the `json` output method. */
  json(): unknown {
    return JSON.parse(this.text());
  }
}

/** How a query run went, without its items. */
export interface QuerySummary {
  itemCount: number;
  /** Server execution time in microseconds. */
  elapsedMicros: number;
  /**
   * How many stored documents an update query created, changed, renamed
   * or deleted; 0 for other queries and from servers before protocol 1.2.
   */
  documentsChanged: number;
}

export interface QueryResult extends QuerySummary {
  items: ResultItem[];
}

/**
 * A full-text index definition. `units` are the paths whose nodes are
 * search results, such as `//entry` or `//sense/example`. Element names
 * are written `local` (no namespace), `Q{uri}local`, `*:local`,
 * `Q{uri}*` or `*`.
 */
export interface FullTextIndex {
  units: string[];
  /** Elements whose text joins the words around it; added to the TEI defaults. */
  inline?: string[];
  /** Use `inline` instead of the TEI defaults rather than adding to them. */
  replaceInline?: boolean;
  /** Elements whose text is left out. */
  skip?: string[];
  /** The language of text without `xml:lang`. */
  language?: "cs" | "la" | "en" | "";
  /** Turn off the medieval Latin spelling rules. */
  noLatinRules?: boolean;
  /**
   * Also file each word under its lemmas, so that `ft:search` with option
   * `lemma` uses the index (FT-07). Off by default.
   */
  lemmas?: boolean;
}

/**
 * The indexes of one collection, as {@link Client.listIndexes} returns
 * them (decision `list-indexes`).
 */
/** The language of a schema (protocol 1.7). */
export type SchemaLanguage = "xsd" | "relax-ng" | "schematron" | "dtd";

/** One way a document breaks its schema (decision `validate-request`). */
export interface ValidationIssue {
  /**
   * The constraint broken: for XML Schema its name, such as
   * `cvc-complex-type.2.4`, empty for what the validator cannot check yet;
   * for Schematron the check's `id`, if it has one; empty for RELAX NG and
   * DTD.
   */
  constraint: string;
  /**
   * The element or attribute, with each element's position among its
   * siblings of the same name: `/letters[1]/letter[2]/@n`. Names in a
   * namespace without a prefix are written `Q{uri}local`. Every language
   * gives paths in this form; empty for an error in a DTD's declarations.
   */
  path: string;
  message: string;
  /** The language of the schema that found it; `xsd` from a server before protocol 1.7. */
  language: SchemaLanguage;
  /**
   * `error` when the document breaks the schema; `warning` and `info` for
   * Schematron checks whose role marks them as advice, which do not make
   * the document invalid.
   */
  severity: "error" | "warning" | "info";
}

/** What {@link Client.validate} found. */
export interface ValidationReport {
  /**
   * `invalid` when an issue is an error; `no-schema` when no schema was
   * named or found, so nothing was checked, and `note` says why.
   */
  status: "valid" | "invalid" | "no-schema";
  /** The schema documents used, such as `/archive/letters.xsd`. */
  schemas: string[];
  issues: ValidationIssue[];
  /** Why nothing was checked; otherwise what was left out, such as a schema that is not stored. */
  note: string;
  /**
   * The languages the document was checked in, in order. From a server
   * before protocol 1.7, which checks XML Schema only, `["xsd"]` when
   * something was checked.
   */
  languages: SchemaLanguage[];
  /**
   * Schemas on plain `http:` that were not downloaded, because
   * `allowHttp` was not set and the server has no copy (protocol 1.8).
   * Ask the user, telling them the dangers, and check again with
   * `allowHttp` if they agree.
   */
  httpSchemas: string[];
}

/** An attribute a schema allows on an element (decision `describe-schema`). */
export interface OutlineAttribute {
  namespace: string;
  local: string;
  /** Whether every declaration of the element requires it. */
  required: boolean;
  /** The values it may take; empty when it may take any. */
  values: string[];
}

/** What a schema allows in an element of one name (decision `describe-schema`). */
export interface OutlineElement {
  namespace: string;
  local: string;
  /** Whether the element may be a document's root. */
  top: boolean;
  /** The children it may have, as `[namespace, local]` pairs. */
  children: [string, string][];
  /** Whether it may also have children the outline cannot list (wildcards). */
  anyChildren: boolean;
  /** Whether it may hold text. */
  text: boolean;
  /** The values its text may take; empty when any. */
  textValues: string[];
  attributes: OutlineAttribute[];
  /** Whether it may also have attributes the outline cannot list. */
  anyAttributes: boolean;
}

/** What {@link Client.describeSchema} found. */
export interface SchemaOutline {
  /** Whether a schema was named and found; when not, `note` says why. */
  found: boolean;
  /** The schema documents read, such as `/archive/letters.xsd`. */
  schemas: string[];
  elements: OutlineElement[];
  note: string;
  /** As {@link ValidationReport.httpSchemas} (protocol 1.8). */
  httpSchemas: string[];
}

const VALIDATION_STATUS: Record<number, ValidationReport["status"]> = {
  [v1.ValidationStatus.VALID]: "valid",
  [v1.ValidationStatus.INVALID]: "invalid",
  [v1.ValidationStatus.NO_SCHEMA]: "no-schema",
};

const SCHEMA_LANGUAGE: Record<number, SchemaLanguage> = {
  [v1.SchemaLanguage.XSD]: "xsd",
  [v1.SchemaLanguage.RELAX_NG]: "relax-ng",
  [v1.SchemaLanguage.SCHEMATRON]: "schematron",
  [v1.SchemaLanguage.DTD]: "dtd",
};

const VALIDATION_SEVERITY: Record<number, ValidationIssue["severity"]> = {
  [v1.ValidationSeverity.WARNING]: "warning",
  [v1.ValidationSeverity.INFO]: "info",
};

/** A report's first frame, as the client gives it. */
function validationReport(r: v1.ValidationReport, issues: ValidationIssue[]): ValidationReport {
  const status = VALIDATION_STATUS[r.status] ?? "no-schema";
  let languages = r.languages.map((l) => SCHEMA_LANGUAGE[l] ?? "xsd");
  // A server before 1.7 does not say, and checks XML Schema only.
  if (languages.length === 0 && status !== "no-schema") languages = ["xsd"];
  return { status, schemas: [...r.schemas], issues, note: r.note, languages, httpSchemas: [...r.httpSchemas] };
}

export interface CollectionIndexes {
  /** The collection's path, such as `letters/1750`. */
  collection: string;
  /** Whether the collection indexes element and attribute values. */
  valueIndex: boolean;
  /** Whether {@link Client.deferValueIndex} turned the value index off until it is built again. */
  valueIndexDeferred: boolean;
  /**
   * Its full-text indexes, by name, as they were declared: `inline` lists
   * what was added to the TEI defaults, or the whole list with
   * `replaceInline`.
   */
  fullText: (FullTextIndex & { name: string })[];
  /**
   * Its declared range indexes, by name (protocol 1.10; empty from an
   * older server).
   */
  range: (RangeIndex & { name: string })[];
}

/** The type a range index key field's values are cast to. */
export type RangeKeyType =
  | "string"
  | "integer"
  | "decimal"
  | "double"
  | "date"
  | "dateTime"
  | "boolean";

/** One key field of a range index. */
export interface RangeKeyField {
  /** An XQuery expression relative to the target node, such as `@date` or `form/orth`. */
  expr: string;
  type: RangeKeyType;
  /**
   * For `string` fields: a collation URI, such as
   * `http://www.w3.org/2013/collation/UCA?lang=cs`. Codepoint order when
   * absent or empty.
   */
  collation?: string;
}

/**
 * A range index (decision `index-admin`): the nodes of `target`, such as
 * `//entry`, keyed by `fields`, most significant first.
 */
export interface RangeIndex {
  target: string;
  fields: RangeKeyField[];
}

const RANGE_KEY_TYPES: [RangeKeyType, v1.RangeKeyType][] = [
  ["string", v1.RangeKeyType.STRING],
  ["integer", v1.RangeKeyType.INTEGER],
  ["decimal", v1.RangeKeyType.DECIMAL],
  ["double", v1.RangeKeyType.DOUBLE],
  ["date", v1.RangeKeyType.DATE],
  ["dateTime", v1.RangeKeyType.DATE_TIME],
  ["boolean", v1.RangeKeyType.BOOLEAN],
];

function rangeKeyTypeToWire(t: RangeKeyType): v1.RangeKeyType {
  return RANGE_KEY_TYPES.find(([n]) => n === t)?.[1] ?? v1.RangeKeyType.UNSPECIFIED;
}

function rangeKeyTypeFromWire(t: v1.RangeKeyType): RangeKeyType {
  return RANGE_KEY_TYPES.find(([, w]) => w === t)?.[0] ?? "string";
}

/**
 * A permission: `read`, `write` or `manage` on a database, or on one
 * collection of it and everything under it; or `create-database`,
 * `manage-users`, `files`, `network` or `processes` on the whole server.
 * The last three let queries reach files, hosts and programs, but only
 * those the server's administrator opened to queries.
 */
export type Grant =
  | { privilege: "read" | "write" | "manage"; database: string; collection?: string }
  | { privilege: "create-database" | "manage-users" | "files" | "network" | "processes" };

/** Who a grant goes to: a role, or one user directly. */
export type GrantHolder = { role: string } | { user: string };

export interface UserInfo {
  name: string;
  roles: string[];
  /** Grants of the user's own, outside any role. */
  grants: Grant[];
}

export interface RoleInfo {
  name: string;
  grants: Grant[];
}

/** The logged-in user's own privileges (decision `own-privileges`). */
export interface Privileges {
  user: string;
  /** The user's roles, `admin` included; that role allows everything and lists no grants. */
  roles: string[];
  /** Every grant that applies to the user: their own and their roles'. */
  grants: Grant[];
}

const PRIVILEGES: Record<Grant["privilege"], v1.Privilege> = {
  read: v1.Privilege.READ,
  write: v1.Privilege.WRITE,
  manage: v1.Privilege.MANAGE,
  "create-database": v1.Privilege.CREATE_DATABASE,
  "manage-users": v1.Privilege.MANAGE_USERS,
  files: v1.Privilege.FILES,
  network: v1.Privilege.NETWORK,
  processes: v1.Privilege.PROCESSES,
};

function grantToWire(g: Grant): MessageInitShape<typeof v1.PermissionGrantSchema> {
  return {
    privilege: PRIVILEGES[g.privilege],
    database: "database" in g ? g.database : "",
    collection: "database" in g ? (g.collection ?? "") : "",
  };
}

function grantFromWire(g: v1.PermissionGrant): Grant {
  switch (g.privilege) {
    case v1.Privilege.CREATE_DATABASE:
      return { privilege: "create-database" };
    case v1.Privilege.MANAGE_USERS:
      return { privilege: "manage-users" };
    case v1.Privilege.FILES:
      return { privilege: "files" };
    case v1.Privilege.NETWORK:
      return { privilege: "network" };
    case v1.Privilege.PROCESSES:
      return { privilege: "processes" };
    default: {
      const privilege = g.privilege === v1.Privilege.MANAGE ? "manage" : g.privilege === v1.Privilege.WRITE ? "write" : "read";
      return g.collection
        ? { privilege, database: g.database, collection: g.collection }
        : { privilege, database: g.database };
    }
  }
}

function holderToWire(
  h: GrantHolder,
): { case: "role"; value: string } | { case: "user"; value: string } {
  return "role" in h ? { case: "role", value: h.role } : { case: "user", value: h.user };
}

/** A document or binary resource, as {@link Client.listCollection} returns it. */
export interface ResourceEntry {
  /** The name inside its collection, without the collection path. */
  name: string;
  /** `xml` for a document, `binary` for anything else. */
  kind: "xml" | "binary";
  /** Stored size in bytes. */
  size: number;
  created: Date;
  changed: Date;
  /**
   * Its version, an opaque token: pass it as `expectedVersion` to store
   * or delete only if nobody changed the document since this listing.
   */
  version: string;
}

/** One level of a database (decision `listing-requests`). */
export interface Listing {
  /** Full paths of the child collections, in name order. */
  collections: string[];
  /** The documents and binary resources, in name order. */
  resources: ResourceEntry[];
}

function resourceFromWire(r: v1.ResourceEntry): ResourceEntry {
  return {
    name: r.name,
    kind: r.kind === v1.ResourceKind.BINARY ? "binary" : "xml",
    size: Number(r.size),
    created: new Date(Number(r.createdUnixMicros / 1000n)),
    changed: new Date(Number(r.changedUnixMicros / 1000n)),
    version: r.version,
  };
}

/** A backup of one database (decision `database-backup`). */
export interface BackupInfo {
  /** The database that was backed up. */
  database: string;
  /** Chosen by the server; sorts in the order the backups were made. */
  id: string;
  /** When the copy was taken. */
  created: Date;
  /** Records copied, over all trees. */
  records: number;
  /** Size of the backup's files, in bytes. */
  bytes: number;
}

/** One file of a backup (decision `backup-transfer`). */
export interface BackupFile {
  /** Its path inside the backup, parts joined with `/`: `backup.json`, or one under `database/`. */
  path: string;
  /** Its size in bytes. */
  size: number;
}

function backupFromWire(b: v1.BackupInfo): BackupInfo {
  return {
    database: b.database,
    id: b.id,
    created: new Date(Number(b.createdUnixMillis)),
    records: Number(b.records),
    bytes: Number(b.bytes),
  };
}

/** How a request in the server log ended. */
export type ServerLogOutcome = "ok" | "error" | "cancelled" | "disconnected";

/** One login attempt or request in the server log (decision `server-log`). */
export interface ServerLogEntry {
  /** Increases by one with each entry, from 1 when the server starts. */
  id: number;
  /** When the request arrived. */
  started: Date;
  /** The session's id; empty for a login that failed. */
  session: string;
  /** The logged-in user; for a login, the name given. */
  user: string;
  /** The client's IP address; empty if unknown. */
  address: string;
  /** The request, as its message is named: `Execute`, `StoreDocument`;
   * `Login` for a login. */
  request: string;
  database: string;
  path: string;
  /** What else it named, in words: a user, a role, an index, a privilege. */
  detail: string;
  /** A query's text, at most its first 4096 bytes. */
  query: string;
  explain: boolean;
  outcome: ServerLogOutcome;
  /** Time from arrival to its last frame, in milliseconds. */
  ms: number;
  /** Items a query returned. */
  items: number;
  /** The error code, such as `urdr:PERM0001`, when `outcome` is "error". */
  code?: string;
  /** The error's message. */
  error?: string;
  /** How the request came (protocol 1.13, decision `http-scope`):
   * `ratatoskr`, or `http` for an HTTP API request, whose `request` is the
   * request that does the same, such as `Execute` for `POST /v1/query`. */
  transport: "ratatoskr" | "http";
  /** An HTTP API request's method, path (without its query string) and
   * status code. */
  http?: { method: string; path: string; status: number };
}

/** Entries of the server log, and the id of the newest one the server has. */
export interface ServerLog {
  entries: ServerLogEntry[];
  /** Lower than the `after` asked for once the server has restarted. */
  lastId: number;
}

const OUTCOMES: Record<number, ServerLogOutcome> = {
  [v1.ServerLogOutcome.OK]: "ok",
  [v1.ServerLogOutcome.ERROR]: "error",
  [v1.ServerLogOutcome.CANCELLED]: "cancelled",
  [v1.ServerLogOutcome.DISCONNECTED]: "disconnected",
};

/** `CREATE_DATABASE` as `CreateDatabase`; a login as `Login`. */
function requestName(type: v1.FrameType): string {
  if (type === v1.FrameType.AUTH_START) return "Login";
  const name = v1.FrameType[type] ?? String(type);
  return name
    .toLowerCase()
    .split("_")
    .map((w) => w.charAt(0).toUpperCase() + w.slice(1))
    .join("");
}

function logEntryFromWire(e: v1.ServerLogEntry): ServerLogEntry {
  return {
    id: Number(e.id),
    started: new Date(Number(e.startedUnixMillis)),
    session: e.session,
    user: e.user,
    address: e.address,
    request: requestName(e.request),
    database: e.database,
    path: e.path,
    detail: e.detail,
    query: e.query,
    explain: e.explain,
    outcome: OUTCOMES[e.outcome] ?? "error",
    ms: Number(e.elapsedMicros) / 1000,
    items: Number(e.items),
    ...(e.error ? { code: `${e.error.prefix}:${e.error.localName}`, error: e.error.message } : {}),
    transport: e.transport === "http" ? "http" : "ratatoskr",
    ...(e.transport === "http" ? { http: { method: e.httpMethod, path: e.httpPath, status: e.httpStatus } } : {}),
  };
}

/** Durations of requests: their count, total and spread (decision `server-metrics`). */
export interface Durations {
  /** How many. */
  count: number;
  /** All of them added up, in milliseconds. */
  totalMs: number;
  /** How many took at most each bound of {@link ServerMetrics.bucketBoundsMs},
   * not cumulative; one more entry counts those above every bound. */
  buckets: number[];
}

/** One kind of request: how its requests ended and how long they took. */
export interface RequestMetrics extends Durations {
  /** As {@link ServerLogEntry.request} names it: `Execute`, `Login`. */
  request: string;
  ok: number;
  error: number;
  cancelled: number;
  disconnected: number;
}

/** What the server has counted since it started (protocol 1.3). */
/** A schema the server downloaded from the web and keeps (decision `schema-sources`). */
export interface SchemaCopy {
  /** The address documents name it by. */
  url: string;
  /** Where it came from, after redirects. */
  source: string;
  bytes: number;
  /** When it was downloaded. */
  fetched: Date;
  /**
   * Downloaded over plain `http:`, which a user agreed to: it may have
   * been changed on the way (protocol 1.8).
   */
  plainHttp: boolean;
}

/** Where the server may download schemas from, and what it keeps. */
export interface SchemaState {
  /** Sites from the server's configuration; only it can change them. */
  fixedSites: string[];
  /** Sites administrators added; the server keeps them. */
  addedSites: string[];
  /** The kept copies, by address. */
  copies: SchemaCopy[];
}

/**
 * The most threads one query or transformation may use on the server, and
 * where the number comes from (protocol 1.17). A number of the server's
 * configuration holds; where it names none, the number an administrator
 * set holds; where there is none either, the default does.
 */
export interface LimitsState {
  /** The threads a request that starts now may use, at least 1. */
  queryCores: number;
  /**
   * The number of the server's configuration, or `undefined`. While there
   * is one, {@link Client.setQueryCores} fails with `urdr:PERM0001`.
   */
  configuredQueryCores?: number;
  /** The number an administrator set, which the server keeps, or `undefined`. */
  keptQueryCores?: number;
  /** What holds where neither is set: the machine's cores, at most four. */
  defaultQueryCores: number;
  /** The largest number {@link Client.setQueryCores} takes. */
  mostQueryCores: number;
}

/** A folder queries may read, and write when `writable` (protocol 1.15). */
export interface OpenFolder {
  /** The folder's full path on the server. */
  path: string;
  /** Whether queries may also write there. */
  writable: boolean;
}

/**
 * The folders and hosts queries may reach (protocol 1.15). What a user sees
 * depends on their grants: administrators see everything, the `files`
 * grant shows the folders and the `network` grant the hosts. Only
 * administrators see `folderRoots`.
 */
export interface SandboxState {
  /** Folders under which administrators may open more folders. */
  folderRoots: string[];
  /** Folders from the server's configuration; only it can change them. */
  fixedFolders: OpenFolder[];
  /** Folders administrators opened; the server keeps them. */
  addedFolders: OpenFolder[];
  /** Host patterns from the server's configuration. */
  fixedHosts: string[];
  /** Host patterns administrators opened; the server keeps them. */
  addedHosts: string[];
}

/** A document whose entries in one index are not those it should have. */
export interface IndexProblem {
  /** Which index; `document` when the document itself cannot be read, and
   * unset for a kind this client does not know. */
  kind?: "document" | "paths" | "values" | "range" | "fulltext";
  /** The name of a range or full-text index, else empty. */
  index: string;
  /** The collection's path; empty when neither the document nor the index
   * is known. */
  collection: string;
  /** The document's name; empty when no document has these entries. */
  document: string;
  /** How many entries it should have, and how many are stored. The same
   * number twice means that some say something else. */
  expected: number;
  stored: number;
  /** What else is known, for people to read; often empty. */
  detail: string;
}

/** What {@link Client.checkIndexes} found. */
export interface IndexCheck {
  /** XML documents read. */
  documents: number;
  /** Stored index entries read. */
  entries: number;
  /** The problems the server listed: at most 1,000. */
  problems: IndexProblem[];
  /** How many problems there are in all; 0 in a sound database. */
  problemCount: number;
  /** Collections with indexes that wait to be built, which were not
   * checked: at most 1,000 names. */
  waiting: string[];
  /** How many such collections there are in all. */
  waitingCount: number;
  elapsedMicros: number;
}

const CHECKED_KINDS: Partial<Record<v1.CheckedIndex, IndexProblem["kind"]>> = {
  [v1.CheckedIndex.DOCUMENT]: "document",
  [v1.CheckedIndex.PATHS]: "paths",
  [v1.CheckedIndex.VALUES]: "values",
  [v1.CheckedIndex.RANGE]: "range",
  [v1.CheckedIndex.FULL_TEXT]: "fulltext",
};

function indexCheckFromWire(c: v1.IndexesChecked): IndexCheck {
  return {
    documents: Number(c.documents),
    entries: Number(c.entries),
    problems: c.problems.map((p) => ({
      kind: CHECKED_KINDS[p.kind],
      index: p.index,
      collection: p.collection,
      document: p.document,
      expected: Number(p.expected),
      stored: Number(p.stored),
      detail: p.detail,
    })),
    problemCount: Number(c.problemCount),
    waiting: c.waiting,
    waitingCount: Number(c.waitingCount),
    elapsedMicros: Number(c.elapsedMicros),
  };
}

/** One database's files and state. */
export interface DatabaseMetrics {
  /** Its folder name, which is its name unless that needs escaping. */
  database: string;
  /** Bytes of its files. */
  bytes: number;
  /** Bytes of them that are the write-ahead log (protocol 1.20). */
  logBytes?: number;
  /** False when it takes no changes: its disk was full or failed, or it
   * cannot be opened. Unset when the server does not say (before protocol
   * 1.20). */
  writable?: boolean;
}

/** The disk that holds one of the server's folders (protocol 1.20). */
export interface DiskSpace {
  /** `databases` or `backups`; both give the same numbers on one disk. */
  folder: string;
  /** Bytes the server can still write there. */
  freeBytes: number;
  sizeBytes: number;
}

export interface ServerMetrics {
  /** When these were read. */
  read: Date;
  serverVersion: string;
  uptimeMs: number;
  /** Connections per transport: `ratatoskr`, and `http` for HTTP and WebSocket. */
  connections: { transport: string; open: number; total: number }[];
  /** Upper bounds of the duration buckets, in milliseconds. */
  bucketBoundsMs: number[];
  /** Per kind of request, logins too. */
  requests: RequestMetrics[];
  /** HTTP API requests by status code. */
  httpStatuses: { status: number; count: number }[];
  /** HTTP API request durations. */
  http: Durations;
  /** Each database's size on disk, by its folder name. */
  databases: DatabaseMetrics[];
  /** The disks of the server's folders; empty before protocol 1.20. */
  disks: DiskSpace[];
  /** Memory the server uses now; unset before protocol 1.20 and where the
   * system does not tell (Linux does). */
  memoryBytes?: number;
}

function metricsFromWire(m: v1.Metrics): ServerMetrics {
  const httpCount = m.httpStatuses.reduce((n, s) => n + Number(s.count), 0);
  return {
    read: new Date(),
    serverVersion: m.serverVersion,
    uptimeMs: Number(m.uptimeMillis),
    connections: m.connections.map((c) => ({ transport: c.transport, open: Number(c.open), total: Number(c.total) })),
    bucketBoundsMs: m.bucketBoundsSeconds.map((s) => s * 1000),
    requests: m.requests.map((r) => {
      const [ok, error, cancelled, disconnected] = [r.ok, r.error, r.cancelled, r.disconnected].map(Number);
      return {
        request: requestName(r.request),
        ok,
        error,
        cancelled,
        disconnected,
        count: ok + error + cancelled + disconnected,
        totalMs: Number(r.totalMicros) / 1000,
        buckets: r.buckets.map(Number),
      };
    }),
    httpStatuses: m.httpStatuses.map((s) => ({ status: s.status, count: Number(s.count) })),
    http: { count: httpCount, totalMs: Number(m.httpTotalMicros) / 1000, buckets: m.httpBuckets.map(Number) },
    databases: m.databases.map((d) => ({
      database: d.database,
      bytes: Number(d.bytes),
      ...(d.logBytes !== undefined ? { logBytes: Number(d.logBytes) } : {}),
      ...(d.writable !== undefined ? { writable: d.writable } : {}),
    })),
    disks: m.disks.map((d) => ({ folder: d.folder, freeBytes: Number(d.freeBytes), sizeBytes: Number(d.sizeBytes) })),
    ...(m.memoryBytes !== undefined ? { memoryBytes: Number(m.memoryBytes) } : {}),
  };
}

export type StoreMode = "create" | "replace" | "upsert";

const STORE_MODE: Record<StoreMode, v1.StoreMode> = {
  create: v1.StoreMode.CREATE,
  replace: v1.StoreMode.REPLACE,
  upsert: v1.StoreMode.UPSERT,
};

/** Receives the frames of one request. Returns true when the request is over. */
type Handler = { onFrame(frame: Frame): boolean; onError(error: Error): void };

/** Room left in a frame for the fields around a document piece. */
const PIECE_OVERHEAD = 1024;

/** A logged-in connection. */
export class Client {
  private buf = new Uint8Array(0);
  private waiting: Array<{ resolve: (f: Frame) => void; reject: (e: Error) => void }> = [];
  private early: Frame[] = [];
  private handlers = new Map<number, Handler>();
  private nextId = 1;
  private closedWith: Error | undefined;
  private serverMaxFrame = HANDSHAKE_MAX_FRAME_SIZE;
  private ready = false;
  /** The authenticated user. */
  user = "";
  /** The server-assigned session id. */
  sessionId = "";
  /** The server's `Welcome`. */
  welcome: v1.Welcome | undefined;

  private constructor(
    private readonly transport: Transport,
    private readonly maxFrameSize: number,
  ) {}

  /** Runs the handshake and SCRAM login on an open transport. */
  static async open(transport: Transport, credentials: Credentials, maxFrameSize = DEFAULT_MAX_FRAME_SIZE): Promise<Client> {
    const client = new Client(transport, maxFrameSize);
    transport.start(
      (bytes) => client.receive(bytes),
      (error) => client.fail(error ?? new ConnectionClosedError()),
    );
    try {
      await client.handshake(credentials);
    } catch (e) {
      transport.close();
      throw e;
    }
    return client;
  }

  private async handshake(credentials: Credentials): Promise<void> {
    this.send(0, v1.FrameType.HELLO, {
      versions: [{ major: PROTOCOL_VERSION.major, minor: PROTOCOL_VERSION.minor }],
      clientName: CLIENT_NAME,
      clientVersion: CLIENT_VERSION,
      maxFrameSize: this.maxFrameSize,
    });
    const welcome = await this.expect(v1.FrameType.WELCOME);
    this.welcome = welcome.message as v1.Welcome;
    this.serverMaxFrame = this.welcome.maxFrameSize || DEFAULT_MAX_FRAME_SIZE;

    if (credentials.token !== undefined) return this.tokenLogin(credentials.token);
    const binding = this.transport.channelBinding;
    const plus = binding !== undefined && this.welcome.authMechanisms.includes(SCRAM_SHA_256_PLUS);
    if (!plus && !this.welcome.authMechanisms.includes(SCRAM_SHA_256)) {
      throw new Error("the server offers no SCRAM mechanism this client supports");
    }
    const scram = new ScramClient(credentials.username, credentials.password, binding, undefined, plus);
    this.send(0, v1.FrameType.AUTH_START, { mechanism: scram.mechanism, initialResponse: scram.clientFirst() });
    const challenge = await this.expect(v1.FrameType.AUTH_CHALLENGE);
    const final = await scram.clientFinal((challenge.message as v1.AuthChallenge).data);
    this.send(0, v1.FrameType.AUTH_RESPONSE, { data: final });
    const ready = (await this.expect(v1.FrameType.READY)).message as v1.Ready;
    scram.verifyServerFinal(ready.finalData);
    this.user = ready.user;
    this.sessionId = ready.sessionId;
    this.ready = true;
    for (const f of this.early.splice(0)) this.route(f);
  }

  /** Logs in with a login token. The server sends no proof of its own:
   * TLS, with the certificate checked, says who it is. */
  private async tokenLogin(token: string): Promise<void> {
    if (!this.welcome!.authMechanisms.includes(TOKEN_MECHANISM)) {
      throw new Error(`the server does not take login tokens; they need protocol 1.${TOKENS_MINOR}`);
    }
    this.send(0, v1.FrameType.AUTH_START, {
      mechanism: TOKEN_MECHANISM,
      initialResponse: new TextEncoder().encode(token),
    });
    const ready = (await this.expect(v1.FrameType.READY)).message as v1.Ready;
    this.user = ready.user;
    this.sessionId = ready.sessionId;
    this.ready = true;
    for (const f of this.early.splice(0)) this.route(f);
  }

  /** Waits for the next session frame and checks its type. */
  private async expect(type: MessageFrameType): Promise<Frame> {
    const frame = await new Promise<Frame>((resolve, reject) => {
      if (this.closedWith) return reject(this.closedWith);
      this.waiting.push({ resolve, reject });
    });
    if (frame.type === v1.FrameType.ERROR) throw toError(frame.message as v1.Error);
    if (frame.type !== type) {
      throw new ProtocolError("PROT0003", `expected frame type ${type}, got ${frame.type}`);
    }
    return frame;
  }

  private receive(bytes: Uint8Array): void {
    const joined = new Uint8Array(this.buf.length + bytes.length);
    joined.set(this.buf);
    joined.set(bytes, this.buf.length);
    this.buf = joined;
    try {
      for (;;) {
        const decoded = decodeFrame(this.buf, this.maxFrameSize);
        if (!decoded) break;
        this.buf = this.buf.subarray(decoded.used);
        this.dispatch(decoded.frame);
      }
    } catch (e) {
      this.fail(e as Error);
      this.transport.close();
    }
  }

  private dispatch(frame: Frame): void {
    if (!this.ready) {
      const w = this.waiting.shift();
      if (w) w.resolve(frame);
      else this.early.push(frame);
      return;
    }
    this.route(frame);
  }

  private route(frame: Frame): void {
    if (frame.requestId === 0) {
      if (frame.type === v1.FrameType.ERROR) {
        const error = toError(frame.message as v1.Error);
        if (error.fatal) this.fail(error);
      } else if (frame.type === v1.FrameType.GOODBYE) {
        this.fail(new ConnectionClosedError(`server said goodbye: ${(frame.message as v1.Goodbye).message || "closing"}`));
        this.transport.close();
      }
      return;
    }
    const handler = this.handlers.get(frame.requestId);
    if (!handler) return;
    if (frame.type === v1.FrameType.ERROR) {
      this.handlers.delete(frame.requestId);
      handler.onError(toError(frame.message as v1.Error));
    } else if (handler.onFrame(frame)) {
      this.handlers.delete(frame.requestId);
    }
  }

  private fail(error: Error): void {
    if (this.closedWith) return;
    this.closedWith = error;
    for (const w of this.waiting.splice(0)) w.reject(error);
    for (const h of this.handlers.values()) h.onError(error);
    this.handlers.clear();
  }

  private send<T extends MessageFrameType>(
    requestId: number,
    type: T,
    init: MessageInitShape<(typeof MESSAGE_SCHEMAS)[T]>,
  ): void {
    if (this.closedWith) throw this.closedWith;
    const message = create(MESSAGE_SCHEMAS[type], init as never);
    this.transport.write(encodeFrame({ type, flags: 0, requestId, message } as Frame, this.serverMaxFrame));
  }

  private allocateId(): number {
    for (;;) {
      const id = this.nextId;
      this.nextId = this.nextId >= 0xffff_ffff ? 1 : this.nextId + 1;
      if (!this.handlers.has(id)) return id;
    }
  }

  /**
   * Starts a request: registers `handler`, then sends the first frame.
   * Returns the request id.
   */
  private request<T extends MessageFrameType>(
    type: T,
    init: MessageInitShape<(typeof MESSAGE_SCHEMAS)[T]>,
    handler: Handler,
  ): number {
    if (this.closedWith) throw this.closedWith;
    const id = this.allocateId();
    this.handlers.set(id, handler);
    try {
      this.send(id, type, init);
    } catch (e) {
      this.handlers.delete(id);
      throw e;
    }
    return id;
  }

  /** A request answered by `ResourceDone`. */
  private resource<T extends MessageFrameType>(
    type: T,
    init: MessageInitShape<(typeof MESSAGE_SCHEMAS)[T]>,
  ): Promise<void> {
    return new Promise((resolve, reject) => {
      this.request(type, init, {
        onFrame: (f) => {
          if (f.type === v1.FrameType.RESOURCE_DONE) {
            resolve();
            return true;
          }
          return false;
        },
        onError: reject,
      });
    });
  }

  createDatabase(name: string): Promise<void> {
    return this.resource(v1.FrameType.CREATE_DATABASE, { name });
  }

  dropDatabase(name: string): Promise<void> {
    return this.resource(v1.FrameType.DROP_DATABASE, { name });
  }

  /**
   * Compacts a database: the server copies the newest version of every
   * record, packed, into fresh files that replace the old ones, so the
   * files shrink to what the data needs. Reads and writes go on
   * meanwhile. Refused while a transaction is open. Needs `manage` on the
   * database. Resolves with the records copied and the data file's size
   * before and after, in bytes.
   */
  compactDatabase(name: string): Promise<v1.DatabaseCompacted> {
    return new Promise((resolve, reject) => {
      this.request(
        v1.FrameType.COMPACT_DATABASE,
        { name },
        {
          onFrame: (f) => {
            if (f.type === v1.FrameType.DATABASE_COMPACTED) {
              resolve(f.message);
              return true;
            }
            return false;
          },
          onError: reject,
        },
      );
    });
  }

  /**
   * Checks every index of a database: the server reads every document,
   * works out the entries it should have in each index, and compares them
   * with those stored. Changes nothing, and reads and writes go on
   * meanwhile. In a sound database `problemCount` is 0. A `signal` stops a
   * long check, which then fails with `urdr:CANC0001`. Needs `manage` on
   * the database and protocol 1.21 (decision `index-check`).
   */
  checkIndexes(name: string, options: { signal?: AbortSignal } = {}): Promise<IndexCheck> {
    const v = this.welcome?.version;
    if (v && v.major === 1 && v.minor < CHECK_INDEXES_MINOR) {
      return Promise.reject(
        new Error(
          `the server speaks protocol ${v.major}.${v.minor}, which cannot check indexes; that needs 1.${CHECK_INDEXES_MINOR}`,
        ),
      );
    }
    const { signal } = options;
    return new Promise((resolve, reject) => {
      let onAbort = () => {};
      const cleanup = () => signal?.removeEventListener("abort", onAbort);
      const id = this.request(
        v1.FrameType.CHECK_INDEXES,
        { name },
        {
          onFrame: (f) => {
            if (f.type !== v1.FrameType.INDEXES_CHECKED) return false;
            cleanup();
            resolve(indexCheckFromWire(f.message as v1.IndexesChecked));
            return true;
          },
          onError: (e) => {
            cleanup();
            reject(e);
          },
        },
      );
      onAbort = () => {
        if (this.handlers.has(id) && !this.closedWith) this.send(id, v1.FrameType.CANCEL, {});
      };
      if (signal?.aborted) onAbort();
      else signal?.addEventListener("abort", onAbort, { once: true });
    });
  }

  /** Creates a collection; `path` may be nested (`a/b`) if its parent exists. */
  createCollection(database: string, path: string): Promise<void> {
    return this.resource(v1.FrameType.CREATE_COLLECTION, { database, path });
  }

  dropCollection(database: string, path: string): Promise<void> {
    return this.resource(v1.FrameType.DROP_COLLECTION, { database, path });
  }

  /**
   * Creates a full-text index on a collection and builds it for the
   * stored documents. `ft:search` over the index's unit paths then uses
   * it. Needs `manage` on the collection. Rejects with `urdr:INDX0001` if
   * the definition is invalid, and `urdr:RES0002` if the name is taken.
   * Rejects `lemmas` before protocol 1.14, whose servers would ignore it.
   */
  createFullTextIndex(
    database: string,
    collection: string,
    name: string,
    index: FullTextIndex,
  ): Promise<void> {
    const v = this.welcome?.version;
    if (index.lemmas && v && v.major === 1 && v.minor < FULLTEXT_LEMMAS_MINOR) {
      return Promise.reject(
        new Error(
          `the server speaks protocol ${v.major}.${v.minor}, which builds no full-text index with lemmas; that needs 1.${FULLTEXT_LEMMAS_MINOR}`,
        ),
      );
    }
    return this.resource(v1.FrameType.CREATE_FULL_TEXT_INDEX, {
      database,
      collection,
      name,
      units: index.units,
      inline: index.inline ?? [],
      replaceInline: index.replaceInline ?? false,
      skip: index.skip ?? [],
      language: index.language ?? "",
      noLatinRules: index.noLatinRules ?? false,
      lemmas: index.lemmas ?? false,
    });
  }

  dropFullTextIndex(database: string, collection: string, name: string): Promise<void> {
    return this.resource(v1.FrameType.DROP_FULL_TEXT_INDEX, { database, collection, name });
  }

  /** Rejects unless the server knows index administration (protocol 1.10). */
  private indexAdminOffered(): Promise<void> {
    const v = this.welcome?.version;
    if (v && v.major === 1 && v.minor < INDEX_ADMIN_MINOR) {
      return Promise.reject(
        new Error(
          `the server speaks protocol ${v.major}.${v.minor}, which cannot manage range indexes or collection settings; that needs 1.${INDEX_ADMIN_MINOR}`,
        ),
      );
    }
    return Promise.resolve();
  }

  /**
   * Declares a range index on a collection (decision `index-admin`) and
   * builds it for the stored documents. Queries with the collection's
   * documents as context use it where its answer is exact. Needs `manage`
   * on the collection. Rejects with `urdr:INDX0001` if the definition is
   * invalid or a key fails on a stored document, and `urdr:RES0002` if the
   * name is taken.
   */
  async createRangeIndex(
    database: string,
    collection: string,
    name: string,
    index: RangeIndex,
  ): Promise<void> {
    await this.indexAdminOffered();
    return this.resource(v1.FrameType.CREATE_RANGE_INDEX, {
      database,
      collection,
      name,
      target: index.target,
      fields: index.fields.map((f) => ({
        expr: f.expr,
        type: rangeKeyTypeToWire(f.type),
        collation: f.collation ?? "",
      })),
    });
  }

  /** Drops a range index. Needs `manage` on the collection. */
  async dropRangeIndex(database: string, collection: string, name: string): Promise<void> {
    await this.indexAdminOffered();
    return this.resource(v1.FrameType.DROP_RANGE_INDEX, { database, collection, name });
  }

  /**
   * Turns the value index of a collection on or off (decision
   * `index-admin`). Off, lookups use the path index at once. On, the index
   * is built at once when this user has `manage` on the database, and
   * otherwise when the database has been idle for five minutes;
   * {@link listIndexes} shows it as deferred until then. Needs `manage` on
   * the collection.
   */
  async setValueIndex(database: string, collection: string, on: boolean): Promise<void> {
    await this.indexAdminOffered();
    return this.resource(v1.FrameType.SET_COLLECTION_SETTINGS, {
      database,
      collection,
      valueIndex: on,
    });
  }

  /**
   * Turns off the value index of a collection for a big import: the
   * documents stored next go in several times faster, and each is visible
   * at once. Queries in the collection give the same answers, more slowly,
   * until {@link buildValueIndexes}. Needs `write` on the collection.
   */
  deferValueIndex(database: string, collection: string): Promise<void> {
    return this.resource(v1.FrameType.DEFER_VALUE_INDEX, { database, collection });
  }

  /**
   * The indexes of a collection, or of every collection of the database
   * this user may read when `collection` is empty, in path order: whether
   * each keeps a value index, whether that index is deferred, and its
   * full-text and range indexes as they were declared. Needs `read` on the
   * collection; rejects with `urdr:RES0001` if it does not exist.
   */
  listIndexes(database: string, collection = ""): Promise<CollectionIndexes[]> {
    return this.list(
      v1.FrameType.LIST_INDEXES,
      v1.FrameType.INDEX_LIST,
      (f) =>
        (f.message as v1.IndexList).collections.map((c) => ({
          collection: c.collection,
          valueIndex: c.valueIndex,
          valueIndexDeferred: c.valueIndexDeferred,
          fullText: c.fullText.map((t) => ({
            name: t.name,
            units: [...t.units],
            inline: [...t.inline],
            replaceInline: t.replaceInline,
            skip: [...t.skip],
            language: t.language as FullTextIndex["language"],
            noLatinRules: t.noLatinRules,
            lemmas: t.lemmas,
          })),
          range: c.range.map((r) => ({
            name: r.name,
            target: r.target,
            fields: r.fields.map((f) => ({
              expr: f.expr,
              type: rangeKeyTypeFromWire(f.type),
              ...(f.collation ? { collation: f.collation } : {}),
            })),
          })),
        })),
      { database, collection },
    );
  }

  /**
   * Builds every value index of the database that {@link deferValueIndex}
   * turned off, in one step. Writes to the whole database wait meanwhile,
   * so this needs `manage` on the database, as compaction does;
   * `collection` names the collection the import filled.
   */
  buildValueIndexes(database: string, collection: string): Promise<void> {
    return this.resource(v1.FrameType.BUILD_VALUE_INDEXES, { database, collection });
  }

  /**
   * Imports a folder tree into `collection` of `database`, as `urdr import`
   * does. Each file entry is stored as `collection/PATH`; each folder
   * becomes a sub-collection of the same name, recursively. XML
   * documents, schemas and stylesheets are stored as XML, and XQuery and
   * XPath files byte for byte (`importKind`); `options.kind` chooses
   * otherwise. Other files are listed as skipped.
   * `collection` is created if it does not exist (its parent must), and so
   * are the sub-collections. Documents that exist are replaced, so
   * importing again brings the database up to date with the folder.
   *
   * The entries come from wherever the caller has them: `importPath` reads
   * a file or folder from disk in Node.js, and in a browser a folder picker
   * (`<input type="file" webkitdirectory>`) gives `File`s whose
   * `webkitRelativePath` is the path.
   *
   * A file the server refuses (not well-formed, a name it does not accept,
   * no permission) is listed in {@link ImportReport.failed} and the import
   * goes on. Two documents are in flight at a time: the next is sent, and
   * parsed by the server, while the last one is stored.
   *
   * A big import stores its documents without value index entries and
   * builds the value index once at its end (`bulk: "auto"`, decision
   * `bulk-import`); each document is visible as soon as it is stored, and
   * queries give the same answers meanwhile, more slowly. Building the
   * index needs `manage` on the database: without it the server builds it
   * once the database has been idle ({@link ImportReport.buildLeftToServer}).
   * A big import also compacts the database at its end
   * (`compaction: "auto"`).
   *
   * Rejects if the connection fails, `collection` cannot be created, or the
   * build of the value indexes or the compaction fails.
   */
  importFiles(
    database: string,
    collection: string,
    entries: Iterable<ImportEntry>,
    options: ImportOptions = {},
  ): Promise<ImportReport> {
    return importEntries(this, database, collection, entries, options);
  }

  /**
   * Deletes a document. With `expectedVersion`, only if it is still at that
   * version; otherwise rejects with `urdr:RES0004`
   * ({@link UrdrError.isVersionConflict}), also if it no longer exists.
   */
  deleteDocument(
    database: string,
    path: string,
    options: { expectedVersion?: string } = {},
  ): Promise<void> {
    return this.deleteIn(database, path, options, 0n);
  }

  private deleteIn(
    database: string,
    path: string,
    options: { expectedVersion?: string },
    transaction: bigint,
  ): Promise<void> {
    try {
      this.checkConditional(options.expectedVersion);
    } catch (e) {
      return Promise.reject(e as Error);
    }
    return this.resource(v1.FrameType.DELETE_DOCUMENT, {
      database,
      path,
      expectedVersion: options.expectedVersion ?? "",
      transaction,
    });
  }

  /**
   * Throws if `expected` is given but empty, or the server is too old to
   * check it: such a server ignores the field and would store or delete
   * unchecked.
   */
  private checkConditional(expected: string | undefined): void {
    if (expected === undefined) return;
    if (expected === "") throw new Error("an expected version may not be empty");
    const v = this.welcome?.version;
    if (v && v.major === 1 && v.minor < CONDITIONAL_STORE_MINOR) {
      throw new Error(
        `the server speaks protocol ${v.major}.${v.minor}, which cannot check an expected version; it needs 1.${CONDITIONAL_STORE_MINOR}`,
      );
    }
  }

  /**
   * Stores an XML document. A string is sent as UTF-8; pass bytes to store
   * a document exactly as it is in a file. Large documents are sent in
   * pieces. Resolves with the document's new version.
   *
   * With `expectedVersion` (from {@link retrieveDocumentVersioned}, a
   * listing or an earlier store), the document is stored only if it is
   * still at that version: nobody stored, deleted or created it since.
   * Otherwise nothing is stored and the promise rejects with
   * `urdr:RES0004` ({@link UrdrError.isVersionConflict}). `mode` is checked
   * first (decision `conditional-store`).
   */
  storeDocument(
    database: string,
    path: string,
    content: string | Uint8Array,
    options: { mode?: StoreMode; expectedVersion?: string } = {},
  ): Promise<string> {
    return this.storeIn(database, path, content, options, 0n);
  }

  /**
   * Stores a binary resource: the bytes are kept exactly as sent and not
   * parsed (decision `binary-store`). A string is sent as UTF-8, so an
   * XQuery or XPath file can be stored as text. An XML document and a
   * binary resource share one name space, so either may replace the
   * other. `mode` and `expectedVersion` work as for {@link storeDocument}.
   * Resolves with the new version. Needs protocol 1.6: an older server
   * would parse the bytes as XML, so the client refuses.
   */
  storeBinary(
    database: string,
    path: string,
    content: string | Uint8Array,
    options: { mode?: StoreMode; expectedVersion?: string } = {},
  ): Promise<string> {
    return this.storeIn(database, path, content, { ...options, binary: true }, 0n);
  }

  private storeIn(
    database: string,
    path: string,
    content: string | Uint8Array,
    options: { mode?: StoreMode; expectedVersion?: string; binary?: boolean },
    transaction: bigint,
  ): Promise<string> {
    try {
      this.checkConditional(options.expectedVersion);
      const v = this.welcome?.version;
      if (options.binary && v && v.major === 1 && v.minor < BINARY_STORE_MINOR) {
        throw new Error(
          `the server speaks protocol ${v.major}.${v.minor}, which cannot store binary resources; it needs 1.${BINARY_STORE_MINOR}`,
        );
      }
    } catch (e) {
      return Promise.reject(e as Error);
    }
    const data = typeof content === "string" ? new TextEncoder().encode(content) : content;
    const piece = Math.max(1024, this.serverMaxFrame - PIECE_OVERHEAD);
    return new Promise((resolve, reject) => {
      const id = this.request(
        v1.FrameType.STORE_DOCUMENT,
        {
          database,
          path,
          mode: STORE_MODE[options.mode ?? "upsert"],
          data: data.subarray(0, piece),
          continued: data.length > piece,
          expectedVersion: options.expectedVersion ?? "",
          transaction,
          kind: options.binary ? v1.ResourceKind.BINARY : v1.ResourceKind.UNSPECIFIED,
        },
        {
          onFrame: (f) => {
            if (f.type === v1.FrameType.RESOURCE_DONE) {
              resolve((f.message as v1.ResourceDone).version);
              return true;
            }
            return false;
          },
          onError: reject,
        },
      );
      try {
        for (let at = piece; at < data.length; at += piece) {
          this.send(id, v1.FrameType.DOCUMENT_DATA, {
            data: data.subarray(at, at + piece),
            continued: at + piece < data.length,
          });
        }
      } catch (e) {
        reject(e as Error);
      }
    });
  }

  /**
   * Checks `content` against its schemas as the document `path` of
   * `database` would be stored, without storing it (decision
   * `validate-request`). `schema` names the schema, such as
   * `/archive/letters.xsd` or a path relative to `path`; without it the
   * server uses the ones the document's location hints name: from protocol
   * 1.7 in XML Schema, RELAX NG (with embedded Schematron rules),
   * Schematron and DTD, before it XML Schema only. Needs `read`
   * on `path`'s collection and on the schema. A text that is not
   * well-formed fails with `urdr:DOC0001`, an unusable schema with
   * `urdr:SCHM0001`.
   */
  validate(
    database: string,
    path: string,
    content: string | Uint8Array,
    options: { schema?: string; allowHttp?: boolean } = {},
  ): Promise<ValidationReport> {
    // Validate came with protocol 1.1; an older server would end the
    // connection over a frame type it does not know.
    if ((this.welcome?.version?.minor ?? 0) < VALIDATE_MINOR) {
      return Promise.reject(new Error("this server does not offer Validate (it needs protocol 1.1)"));
    }
    const data = typeof content === "string" ? new TextEncoder().encode(content) : content;
    const piece = Math.max(1024, this.serverMaxFrame - PIECE_OVERHEAD);
    return new Promise((resolve, reject) => {
      let report: ValidationReport | undefined;
      const id = this.request(
        v1.FrameType.VALIDATE,
        {
          database,
          path,
          schema: options.schema ?? "",
          allowHttp: options.allowHttp ?? false,
          data: data.subarray(0, piece),
          continued: data.length > piece,
        },
        {
          onFrame: (f) => {
            if (f.type === v1.FrameType.VALIDATION_REPORT) {
              const r = f.message as v1.ValidationReport;
              const issues: ValidationIssue[] = r.issues.map((i) => ({
                constraint: i.constraint,
                path: i.path,
                message: i.message,
                language: SCHEMA_LANGUAGE[i.language] ?? "xsd",
                severity: VALIDATION_SEVERITY[i.severity] ?? "error",
              }));
              if (report) report.issues.push(...issues);
              else report = validationReport(r, issues);
              return false;
            }
            if (f.type === v1.FrameType.RESOURCE_DONE) {
              if (report) resolve(report);
              else reject(new Error("the server answered Validate without a report"));
              return true;
            }
            return false;
          },
          onError: reject,
        },
      );
      try {
        for (let at = piece; at < data.length; at += piece) {
          this.send(id, v1.FrameType.DOCUMENT_DATA, {
            data: data.subarray(at, at + piece),
            continued: at + piece < data.length,
          });
        }
      } catch (e) {
        reject(e as Error);
      }
    });
  }

  /**
   * Describes the schema of `content`, the document `path` of `database`
   * as it would be stored, as an outline for an editor's suggestions
   * (decision `describe-schema`): for each element name, the children,
   * attributes and values the schema allows. The schema is found as
   * {@link Client.validate} finds it, from `schema` or the document's
   * location hints; XML Schema and RELAX NG (XML syntax) are read. Needs
   * `read` on `path`'s collection and on the schema. A text that is not
   * well-formed fails with `urdr:DOC0001`, an unusable schema with
   * `urdr:SCHM0001`.
   */
  describeSchema(
    database: string,
    path: string,
    content: string | Uint8Array,
    options: { schema?: string; allowHttp?: boolean } = {},
  ): Promise<SchemaOutline> {
    if ((this.welcome?.version?.minor ?? 0) < DESCRIBE_SCHEMA_MINOR) {
      return Promise.reject(new Error("this server does not offer DescribeSchema (it needs protocol 1.5)"));
    }
    const data = typeof content === "string" ? new TextEncoder().encode(content) : content;
    const piece = Math.max(1024, this.serverMaxFrame - PIECE_OVERHEAD);
    return new Promise((resolve, reject) => {
      let outline: SchemaOutline | undefined;
      const id = this.request(
        v1.FrameType.DESCRIBE_SCHEMA,
        {
          database,
          path,
          schema: options.schema ?? "",
          allowHttp: options.allowHttp ?? false,
          data: data.subarray(0, piece),
          continued: data.length > piece,
        },
        {
          onFrame: (f) => {
            if (f.type === v1.FrameType.SCHEMA_OUTLINE) {
              const o = f.message as v1.SchemaOutline;
              const elements = o.elements.map((e) => ({
                namespace: e.name?.namespace ?? "",
                local: e.name?.local ?? "",
                top: e.top,
                children: e.children.map((c): [string, string] => [c.namespace, c.local]),
                anyChildren: e.anyChildren,
                text: e.text,
                textValues: [...e.textValues],
                attributes: e.attributes.map((a) => ({
                  namespace: a.name?.namespace ?? "",
                  local: a.name?.local ?? "",
                  required: a.required,
                  values: [...a.values],
                })),
                anyAttributes: e.anyAttributes,
              }));
              if (outline) outline.elements.push(...elements);
              else outline = { found: o.found, schemas: [...o.schemas], elements, note: o.note, httpSchemas: [...o.httpSchemas] };
              return false;
            }
            if (f.type === v1.FrameType.RESOURCE_DONE) {
              if (outline) resolve(outline);
              else reject(new Error("the server answered DescribeSchema without an outline"));
              return true;
            }
            return false;
          },
          onError: reject,
        },
      );
      try {
        for (let at = piece; at < data.length; at += piece) {
          this.send(id, v1.FrameType.DOCUMENT_DATA, {
            data: data.subarray(at, at + piece),
            continued: at + piece < data.length,
          });
        }
      } catch (e) {
        reject(e as Error);
      }
    });
  }

  /**
   * Fetches a stored document as UTF-8 XML. It is the same document in the
   * sense of architecture invariant 21: comments, processing instructions,
   * entity references, CDATA sections and the DOCTYPE come back as written;
   * whitespace inside tags and between top-level nodes may differ. From
   * protocol 1.6 a binary resource comes back too, byte for byte;
   * {@link retrieve} says which it is.
   */
  async retrieveDocument(database: string, path: string): Promise<Uint8Array> {
    return (await this.retrieveDocumentVersioned(database, path)).data;
  }

  /**
   * Like {@link retrieveDocument}, with the document's version, read in the
   * same snapshot as the bytes: pass it as `expectedVersion` to
   * {@link storeDocument} to save only if nobody changed the document
   * meanwhile. A server older than conditional stores gives `""`.
   */
  retrieveDocumentVersioned(
    database: string,
    path: string,
  ): Promise<{ data: Uint8Array; version: string }> {
    return this.retrieveIn(database, path, 0n);
  }

  /**
   * Fetches an XML document or, from protocol 1.6, a binary resource,
   * exactly as stored, with its version and which of the two it is
   * (decision `binary-store`). `kind` is undefined from an older server,
   * which fetches XML documents only.
   */
  retrieve(database: string, path: string): Promise<Retrieved> {
    return this.retrieveIn(database, path, 0n);
  }

  private retrieveIn(database: string, path: string, transaction: bigint): Promise<Retrieved> {
    return new Promise((resolve, reject) => {
      const pieces: Uint8Array[] = [];
      this.request(
        v1.FrameType.RETRIEVE_DOCUMENT,
        { database, path, transaction },
        {
          onFrame: (f) => {
            if (f.type === v1.FrameType.DOCUMENT_DATA) {
              pieces.push((f.message as v1.DocumentData).data);
              return false;
            }
            if (f.type === v1.FrameType.RESOURCE_DONE) {
              const done = f.message as v1.ResourceDone;
              resolve({ data: concat(pieces), version: done.version, kind: resourceKind(done.kind) });
              return true;
            }
            return false;
          },
          onError: reject,
        },
      );
    });
  }

  /** A listing: list frames of `type`, then `ResourceDone`. */
  private list<T>(
    type:
      | typeof v1.FrameType.LIST_INDEXES
      | typeof v1.FrameType.LIST_USERS
      | typeof v1.FrameType.LIST_ROLES
      | typeof v1.FrameType.LIST_BACKUPS
      | typeof v1.FrameType.LIST_DATABASES
      | typeof v1.FrameType.LIST_COLLECTION
      | typeof v1.FrameType.SHOW_PRIVILEGES,
    item: v1.FrameType,
    take: (f: Frame) => T[],
    message: { database?: string; path?: string; collection?: string; transaction?: bigint } = {},
  ): Promise<T[]> {
    return new Promise((resolve, reject) => {
      const all: T[] = [];
      this.request(type, message, {
        onFrame: (f) => {
          if (f.type === item) {
            all.push(...take(f));
            return false;
          }
          if (f.type === v1.FrameType.RESOURCE_DONE) {
            resolve(all);
            return true;
          }
          return false;
        },
        onError: reject,
      });
    });
  }

  /** The databases this user may read, in name order. */
  listDatabases(): Promise<string[]> {
    return this.list(v1.FrameType.LIST_DATABASES, v1.FrameType.RESOURCE_LIST, (f) => [
      ...(f.message as v1.ResourceList).databases,
    ]);
  }

  /**
   * What is directly inside a collection, or the database's top-level
   * collections when `path` is empty. Shows only what this user may read;
   * a collection they may not read at all fails with `urdr:PERM0001`.
   */
  async listCollection(database: string, path = ""): Promise<Listing> {
    return this.listCollectionIn(database, path, 0n);
  }

  /** Lists a collection as transaction `transaction` sees it, or as
   * committed for 0. */
  private async listCollectionIn(database: string, path: string, transaction: bigint): Promise<Listing> {
    const v = this.welcome?.version;
    // An older server would list what is committed now, not what the
    // transaction sees.
    if (transaction !== 0n && v && v.major === 1 && v.minor < LIST_IN_TRANSACTION_MINOR) {
      throw new Error(
        `the server speaks protocol ${v.major}.${v.minor}, which cannot list in a transaction; that needs 1.${LIST_IN_TRANSACTION_MINOR}`,
      );
    }
    const pieces = await this.list(
      v1.FrameType.LIST_COLLECTION,
      v1.FrameType.RESOURCE_LIST,
      (f) => [f.message as v1.ResourceList],
      { database, path, transaction },
    );
    return {
      collections: pieces.flatMap((l) => l.collections),
      resources: pieces.flatMap((l) => l.resources.map(resourceFromWire)),
    };
  }

  /**
   * Creates a user. The password is turned into a SCRAM credential here and
   * never sent. Needs `manage-users`.
   */
  async createUser(name: string, password: string): Promise<void> {
    const credential = await scramCredential(password);
    return this.resource(v1.FrameType.CREATE_USER, { name, credential });
  }

  dropUser(name: string): Promise<void> {
    return this.resource(v1.FrameType.DROP_USER, { name });
  }

  /**
   * Changes a user's password; like {@link createUser}, only a credential
   * travels. Anyone may change their own; another user's needs
   * `manage-users`.
   */
  async setPassword(name: string, password: string): Promise<void> {
    const credential = await scramCredential(password);
    return this.resource(v1.FrameType.SET_CREDENTIAL, { name, credential });
  }

  createRole(name: string): Promise<void> {
    return this.resource(v1.FrameType.CREATE_ROLE, { name });
  }

  /** Drops a role, taking it from every user who has it. */
  dropRole(name: string): Promise<void> {
    return this.resource(v1.FrameType.DROP_ROLE, { name });
  }

  addRole(user: string, role: string): Promise<void> {
    return this.resource(v1.FrameType.ADD_ROLE, { user, role });
  }

  removeRole(user: string, role: string): Promise<void> {
    return this.resource(v1.FrameType.REMOVE_ROLE, { user, role });
  }

  /** Gives a grant to a role, or to one user directly. */
  grant(holder: GrantHolder, grant: Grant): Promise<void> {
    return this.resource(v1.FrameType.GRANT, { grant: grantToWire(grant), holder: holderToWire(holder) });
  }

  revoke(holder: GrantHolder, grant: Grant): Promise<void> {
    return this.resource(v1.FrameType.REVOKE, { grant: grantToWire(grant), holder: holderToWire(holder) });
  }

  /** Every user, `admin` first. Needs `manage-users`. */
  listUsers(): Promise<UserInfo[]> {
    return this.list(v1.FrameType.LIST_USERS, v1.FrameType.USER_LIST, (f) =>
      (f.message as v1.UserList).users.map((u) => ({
        name: u.name,
        roles: [...u.roles],
        grants: u.grants.map(grantFromWire),
      })),
    );
  }

  /** Every role but the built-in `admin`. Needs `manage-users`. */
  listRoles(): Promise<RoleInfo[]> {
    return this.list(v1.FrameType.LIST_ROLES, v1.FrameType.ROLE_LIST, (f) =>
      (f.message as v1.RoleList).roles.map((r) => ({ name: r.name, grants: r.grants.map(grantFromWire) })),
    );
  }

  /**
   * This user's roles and every grant that applies to them, so an app can
   * offer only what the user may do. Any user may ask; the server still
   * checks every request.
   */
  async showPrivileges(): Promise<Privileges> {
    const pieces = await this.list(v1.FrameType.SHOW_PRIVILEGES, v1.FrameType.PRIVILEGES, (f) => [f.message as v1.Privileges]);
    const first = pieces[0];
    return {
      user: first?.user ?? this.user,
      roles: [...(first?.roles ?? [])],
      grants: pieces.flatMap((p) => p.grants.map(grantFromWire)),
    };
  }

  /**
   * Backs up a database into the server's backups folder: a packed copy of
   * its newest committed data, taken at one moment. Reads and writes go on
   * meanwhile. Needs `manage` on the database.
   */
  backupDatabase(name: string): Promise<BackupInfo> {
    return new Promise((resolve, reject) => {
      this.request(
        v1.FrameType.BACKUP_DATABASE,
        { name },
        {
          onFrame: (f) => {
            if (f.type === v1.FrameType.DATABASE_BACKED_UP) {
              const backup = (f.message as v1.DatabaseBackedUp).backup;
              if (backup) {
                resolve(backupFromWire(backup));
              } else {
                reject(new Error("DatabaseBackedUp without a backup"));
              }
              return true;
            }
            return false;
          },
          onError: reject,
        },
      );
    });
  }

  /**
   * The backups this user may see, of `database` or of every database, by
   * database name, then id. With `manage-users` that is every backup;
   * otherwise the backups of the databases the user may manage.
   */
  listBackups(database?: string): Promise<BackupInfo[]> {
    return this.list(
      v1.FrameType.LIST_BACKUPS,
      v1.FrameType.BACKUP_LIST,
      (f) => (f.message as v1.BackupList).backups.map(backupFromWire),
      { database: database ?? "" },
    );
  }

  /**
   * Creates database `name` from backup `id` of `database`. `name` must not
   * exist: a restore never replaces a database, so drop it first to put a
   * backup in its place. Grants are not restored; the caller gets `manage`
   * on the new database. Needs `manage-users`.
   */
  restoreDatabase(database: string, id: string, name: string): Promise<void> {
    return this.resource(v1.FrameType.RESTORE_DATABASE, { database, id, name });
  }

  /** Deletes backup `id` of `database`. Needs `manage-users`. */
  deleteBackup(database: string, id: string): Promise<void> {
    return this.resource(v1.FrameType.DELETE_BACKUP, { database, id });
  }

  /**
   * The files of backup `id` of `database`, with their sizes (protocol
   * 1.19, decision `backup-transfer`). `downloadBackup` in the Node.js
   * entry point copies them all into a folder. Administrators only.
   */
  async backupFiles(database: string, id: string): Promise<BackupFile[]> {
    const t = await this.transferBackup({ action: v1.BackupTransferAction.LIST_FILES, database, id });
    return t.files.map((f) => ({ path: f.path, size: Number(f.size) }));
  }

  /**
   * At most `length` bytes of file `path` of backup `id` of `database`, from
   * `offset`: fewer at the end of the file or when they would not fit in
   * one frame, none past the end. Administrators only.
   */
  async readBackupFile(database: string, id: string, path: string, offset: number, length: number): Promise<Uint8Array> {
    const t = await this.transferBackup({
      action: v1.BackupTransferAction.READ,
      database,
      id,
      path,
      offset: BigInt(offset),
      length,
    });
    return t.data;
  }

  /**
   * Starts an upload of a backup of `database`, which need not exist on
   * this server, and resolves to its token. Administrators only.
   */
  async startBackupUpload(database: string): Promise<string> {
    const t = await this.transferBackup({ action: v1.BackupTransferAction.START_UPLOAD, database });
    return t.upload;
  }

  /**
   * Writes `data` into file `path` of upload `upload` of `database`, from
   * `offset`; pieces may go in any order. Administrators only.
   */
  async writeBackupUpload(database: string, upload: string, path: string, offset: number, data: Uint8Array): Promise<void> {
    await this.transferBackup({
      action: v1.BackupTransferAction.WRITE,
      database,
      upload,
      path,
      offset: BigInt(offset),
      data,
    });
  }

  /**
   * Ends upload `upload` of `database`: its files must be exactly `files`,
   * with their sizes, and hold a backup. Resolves to the backup it became,
   * with an id from the time it was taken; it counts as made by hand, so no
   * schedule deletes it. Administrators only.
   */
  async finishBackupUpload(database: string, upload: string, files: BackupFile[]): Promise<BackupInfo> {
    const t = await this.transferBackup({
      action: v1.BackupTransferAction.FINISH_UPLOAD,
      database,
      upload,
      files: files.map((f) => ({ path: f.path, size: BigInt(f.size) })),
    });
    if (!t.backup) throw new Error("the server sent no backup");
    return backupFromWire(t.backup);
  }

  /** Drops upload `upload` of `database` and what it wrote. Administrators only. */
  async cancelBackupUpload(database: string, upload: string): Promise<void> {
    await this.transferBackup({ action: v1.BackupTransferAction.CANCEL_UPLOAD, database, upload });
  }

  private transferBackup(
    init: MessageInitShape<(typeof MESSAGE_SCHEMAS)[v1.FrameType.TRANSFER_BACKUP]>,
  ): Promise<v1.BackupTransfer> {
    const v = this.welcome?.version;
    if (v && v.major === 1 && v.minor < BACKUP_TRANSFER_MINOR) {
      return Promise.reject(
        new Error(
          `the server speaks protocol ${v.major}.${v.minor}, which cannot copy backups; that needs 1.${BACKUP_TRANSFER_MINOR}`,
        ),
      );
    }
    return new Promise((resolve, reject) => {
      let answer: v1.BackupTransfer | undefined;
      this.request(v1.FrameType.TRANSFER_BACKUP, init, {
        onFrame: (f) => {
          if (f.type === v1.FrameType.BACKUP_TRANSFER) {
            answer = f.message as v1.BackupTransfer;
            return false;
          }
          if (f.type === v1.FrameType.RESOURCE_DONE) {
            if (answer) resolve(answer);
            else reject(new Error("the server sent no BackupTransfer"));
            return true;
          }
          return false;
        },
        onError: reject,
      });
    });
  }

  /**
   * The server log's entries newer than `after`: at most `limit` of them
   * (0: every entry the server keeps), the newest, in id order. Reading the
   * log is not itself logged, so a client may poll with `after` set to the
   * last id it has; when `lastId` comes back lower than `after`, the server
   * has restarted and the client asks again from 0. Only administrators,
   * users with the `admin` role, may read it.
   */
  readServerLog(after = 0, limit = 0): Promise<ServerLog> {
    return new Promise((resolve, reject) => {
      const entries: ServerLogEntry[] = [];
      let lastId = 0;
      this.request(
        v1.FrameType.READ_SERVER_LOG,
        { after: BigInt(after), limit },
        {
          onFrame: (f) => {
            if (f.type === v1.FrameType.SERVER_LOG) {
              entries.push(...f.message.entries.map(logEntryFromWire));
              lastId = Number(f.message.lastId);
              return false;
            }
            if (f.type === v1.FrameType.RESOURCE_DONE) {
              resolve({ entries, lastId });
              return true;
            }
            return false;
          },
          onError: reject,
        },
      );
    });
  }

  /**
   * Reads what the server has counted since it started (protocol 1.3,
   * decision `server-metrics`): connections, requests and logins by outcome
   * with their durations, HTTP API requests, database sizes. Only
   * administrators may; a successful read is not logged, so polling is fine.
   */
  /** Rejects unless the server knows login tokens (protocol 1.9). */
  private tokensOffered(): Promise<void> {
    const v = this.welcome?.version;
    if (v && v.major === 1 && v.minor < TOKENS_MINOR) {
      return Promise.reject(
        new Error(`the server speaks protocol ${v.major}.${v.minor}, which has no login tokens; they need 1.${TOKENS_MINOR}`),
      );
    }
    return Promise.resolve();
  }

  /**
   * A login token for this connection's user (decision `login-tokens`): it
   * logs in again without the password, as `token` in the credentials,
   * until it expires, the password changes or it is revoked. It is an HTTP
   * API bearer token too. Keep it secret, and end it with
   * {@link revokeToken} when it is no longer needed. Asking again on a
   * connection that logged in with a token renews it.
   */
  async createToken(): Promise<LoginToken> {
    await this.tokensOffered();
    return new Promise((resolve, reject) => {
      this.request(
        v1.FrameType.CREATE_TOKEN,
        {},
        {
          onFrame: (f) => {
            if (f.type !== v1.FrameType.TOKEN) return false;
            const t = f.message as v1.Token;
            resolve({ token: t.token, expiresInSeconds: t.expiresInSeconds });
            return true;
          },
          onError: reject,
        },
      );
    });
  }

  /** Ends a login token; resolves also when it had already ended. */
  async revokeToken(token: string): Promise<void> {
    await this.tokensOffered();
    return this.resource(v1.FrameType.REVOKE_TOKEN, { token });
  }

  readMetrics(): Promise<ServerMetrics> {
    const v = this.welcome?.version;
    if (v && v.major === 1 && v.minor < METRICS_MINOR) {
      return Promise.reject(
        new Error(`the server speaks protocol ${v.major}.${v.minor}, which has no metrics; they need 1.${METRICS_MINOR}`),
      );
    }
    return new Promise((resolve, reject) => {
      let metrics: ServerMetrics | undefined;
      this.request(
        v1.FrameType.READ_METRICS,
        {},
        {
          onFrame: (f) => {
            if (f.type === v1.FrameType.METRICS) {
              metrics = metricsFromWire(f.message);
              return false;
            }
            if (f.type === v1.FrameType.RESOURCE_DONE) {
              if (metrics) resolve(metrics);
              else reject(new Error("the server sent no metrics"));
              return true;
            }
            return false;
          },
          onError: reject,
        },
      );
    });
  }

  /**
   * The sites the server downloads schemas from and the copies it keeps
   * (protocol 1.4, decision `schema-sources`). Any user may list them.
   */
  listSchemas(): Promise<SchemaState> {
    return this.manageSchemas(v1.SchemaAction.LIST);
  }

  /**
   * Adds a site schemas may be downloaded from: `tei-c.org`,
   * `*.example.org` (subdomains only), optionally with `:PORT`. It applies
   * at once, for every user and client. Administrators only; addresses
   * inside the server's own network stay refused whatever the list says.
   */
  addSchemaSite(site: string): Promise<SchemaState> {
    return this.manageSchemas(v1.SchemaAction.ADD_SITE, site);
  }

  /**
   * Removes a site an administrator added. Sites from the server's
   * configuration fail with `urdr:PERM0001`. Administrators only.
   */
  removeSchemaSite(site: string): Promise<SchemaState> {
    return this.manageSchemas(v1.SchemaAction.REMOVE_SITE, site);
  }

  /**
   * Downloads the copies at `urls` again, or every copy when `urls` is
   * empty. A failed download keeps the old copy and rejects with
   * `urdr:SCHM0001`. Administrators only.
   */
  refreshSchemas(urls: string[] = []): Promise<SchemaState> {
    return this.manageSchemas(v1.SchemaAction.REFRESH, "", urls);
  }

  /** Removes the copies at `urls`; the next use downloads them again. Administrators only. */
  forgetSchemas(urls: string[]): Promise<SchemaState> {
    return this.manageSchemas(v1.SchemaAction.FORGET, "", urls);
  }

  private manageSchemas(action: v1.SchemaAction, site = "", urls: string[] = []): Promise<SchemaState> {
    const v = this.welcome?.version;
    if (v && v.major === 1 && v.minor < SCHEMAS_MINOR) {
      return Promise.reject(
        new Error(
          `the server speaks protocol ${v.major}.${v.minor}, which cannot manage schemas; that needs 1.${SCHEMAS_MINOR}`,
        ),
      );
    }
    return new Promise((resolve, reject) => {
      let state: SchemaState | undefined;
      this.request(
        v1.FrameType.MANAGE_SCHEMAS,
        { action, site, urls },
        {
          onFrame: (f) => {
            if (f.type === v1.FrameType.SCHEMA_STATE) {
              state = {
                fixedSites: [...f.message.fixedSites],
                addedSites: [...f.message.addedSites],
                copies: f.message.copies.map((c) => ({
                  url: c.url,
                  source: c.source,
                  bytes: Number(c.bytes),
                  fetched: new Date(Number(c.fetchedMillis)),
                  plainHttp: c.plainHttp,
                })),
              };
              return false;
            }
            if (f.type === v1.FrameType.RESOURCE_DONE) {
              if (state) resolve(state);
              else reject(new Error("the server sent no schema state"));
              return true;
            }
            return false;
          },
          onError: reject,
        },
      );
    });
  }

  /**
   * The folders and hosts queries may reach (protocol 1.15). Users see the
   * parts their grants cover; see {@link SandboxState}.
   */
  listSandbox(): Promise<SandboxState> {
    return this.manageSandbox({ action: v1.SandboxAction.LIST });
  }

  /**
   * Opens `folder` (a full path on the server) to queries, for reading, and
   * for writing too when `writable`. The folder must exist and lie under one
   * of the server's folder roots (`--allow-folder-root`). It applies at
   * once and the server keeps it. Administrators only.
   */
  openFolder(folder: string, writable = false): Promise<SandboxState> {
    return this.manageSandbox({ action: v1.SandboxAction.ADD_FOLDER, folder, writable });
  }

  /**
   * Closes a folder an administrator opened. Folders from the server's
   * configuration fail with `urdr:PERM0001`. Administrators only.
   */
  closeFolder(folder: string): Promise<SandboxState> {
    return this.manageSandbox({ action: v1.SandboxAction.REMOVE_FOLDER, folder });
  }

  /**
   * Opens a host to queries: `api.example.org`, `*.example.org`
   * (subdomains only), optionally with `:PORT`. Addresses inside the
   * server's own network stay refused. Administrators only.
   */
  openHost(host: string): Promise<SandboxState> {
    return this.manageSandbox({ action: v1.SandboxAction.ADD_HOST, host });
  }

  /**
   * Closes a host an administrator opened. Hosts from the server's
   * configuration fail with `urdr:PERM0001`. Administrators only.
   */
  closeHost(host: string): Promise<SandboxState> {
    return this.manageSandbox({ action: v1.SandboxAction.REMOVE_HOST, host });
  }

  private manageSandbox(request: {
    action: v1.SandboxAction;
    folder?: string;
    writable?: boolean;
    host?: string;
  }): Promise<SandboxState> {
    const v = this.welcome?.version;
    if (v && v.major === 1 && v.minor < SANDBOX_MINOR) {
      return Promise.reject(
        new Error(
          `the server speaks protocol ${v.major}.${v.minor}, which cannot list or change the folders and hosts queries may reach; that needs 1.${SANDBOX_MINOR}`,
        ),
      );
    }
    return new Promise((resolve, reject) => {
      let state: SandboxState | undefined;
      this.request(v1.FrameType.MANAGE_SANDBOX, request, {
        onFrame: (f) => {
          if (f.type === v1.FrameType.SANDBOX_STATE) {
            const folder = (o: v1.OpenFolder): OpenFolder => ({ path: o.path, writable: o.writable });
            state = {
              folderRoots: [...f.message.folderRoots],
              fixedFolders: f.message.fixedFolders.map(folder),
              addedFolders: f.message.addedFolders.map(folder),
              fixedHosts: [...f.message.fixedHosts],
              addedHosts: [...f.message.addedHosts],
            };
            return false;
          }
          if (f.type === v1.FrameType.RESOURCE_DONE) {
            if (state) resolve(state);
            else reject(new Error("the server sent no sandbox state"));
            return true;
          }
          return false;
        },
        onError: reject,
      });
    });
  }

  /**
   * The most threads one query or transformation may use on this server,
   * and where the number comes from (protocol 1.17). Administrators only.
   */
  limits(): Promise<LimitsState> {
    return this.manageLimits({ action: v1.LimitsAction.LIST });
  }

  /**
   * Sets the most threads one query or transformation may use, from 1 to
   * {@link LimitsState.mostQueryCores}. It holds for every request that
   * starts afterwards, and the server keeps it; a request can still ask for
   * fewer with `cores`. Administrators only. While the server's
   * configuration names a number, that one holds and this fails with
   * `urdr:PERM0001`.
   */
  setQueryCores(cores: number): Promise<LimitsState> {
    return this.manageLimits({ action: v1.LimitsAction.SET_QUERY_CORES, queryCores: cores });
  }

  /**
   * Forgets the number set with {@link setQueryCores}, so that the server's
   * default holds again. Administrators only.
   */
  forgetQueryCores(): Promise<LimitsState> {
    return this.manageLimits({ action: v1.LimitsAction.FORGET_QUERY_CORES });
  }

  private manageLimits(request: {
    action: v1.LimitsAction;
    queryCores?: number;
  }): Promise<LimitsState> {
    const v = this.welcome?.version;
    if (v && v.major === 1 && v.minor < LIMITS_MINOR) {
      return Promise.reject(
        new Error(
          `the server speaks protocol ${v.major}.${v.minor}, which cannot show or set its limits while it runs; that needs 1.${LIMITS_MINOR}`,
        ),
      );
    }
    return new Promise((resolve, reject) => {
      let state: LimitsState | undefined;
      this.request(v1.FrameType.MANAGE_LIMITS, request, {
        onFrame: (f) => {
          if (f.type === v1.FrameType.LIMITS_STATE) {
            const m = f.message;
            state = {
              queryCores: m.queryCores,
              configuredQueryCores: m.configuredQueryCores || undefined,
              keptQueryCores: m.keptQueryCores || undefined,
              defaultQueryCores: m.defaultQueryCores,
              mostQueryCores: m.mostQueryCores,
            };
            return false;
          }
          if (f.type === v1.FrameType.RESOURCE_DONE) {
            if (state) resolve(state);
            else reject(new Error("the server sent no limits"));
            return true;
          }
          return false;
        },
        onError: reject,
      });
    });
  }

  /**
   * Whether the server runs update queries and transactions: it lists
   * `XQUF30` in its languages (protocol 1.2). Without it, update syntax
   * fails with `err:XPST0003` and {@link begin} rejects.
   */
  get supportsUpdates(): boolean {
    return this.welcome?.languages.includes("XQUF30") ?? false;
  }

  /**
   * Begins a transaction on `database` (protocol 1.2): its steps see each
   * other's changes, and nobody else sees them until
   * {@link Transaction.commit} saves them all at once. It belongs to this
   * connection: closing the connection rolls it back. Rejects with
   * `urdr:RES0001` if the database does not exist.
   */
  begin(database: string): Promise<Transaction> {
    const v = this.welcome?.version;
    if (v && v.major === 1 && v.minor < TRANSACTIONS_MINOR) {
      return Promise.reject(
        new Error(`the server speaks protocol ${v.major}.${v.minor}, which has no transactions; they need 1.${TRANSACTIONS_MINOR}`),
      );
    }
    return new Promise((resolve, reject) => {
      this.request(
        v1.FrameType.BEGIN,
        { database },
        {
          onFrame: (f) => {
            if (f.type === v1.FrameType.TRANSACTION_BEGUN) {
              resolve(this.transaction((f.message as v1.TransactionBegun).transaction, database));
              return true;
            }
            return false;
          },
          onError: reject,
        },
      );
    });
  }

  /**
   * The open transaction `id` on `database` that this connection began, as
   * {@link Transaction.id} gave it. A wrong id makes every step reject
   * with `urdr:TXN0003`.
   */
  transaction(id: bigint, database: string): Transaction {
    return new Transaction(this, id, database, {
      query: (q, o) => this.queryIn(q, o, id),
      stream: (q, o) => this.streamIn(q, o, id),
      store: (p, c, o) => this.storeIn(database, p, c, o, id),
      storeBinary: (p, c, o) => this.storeIn(database, p, c, { ...o, binary: true }, id),
      retrieve: (p) => this.retrieveIn(database, p, id),
      list: (p) => this.listCollectionIn(database, p, id),
      remove: (p, o) => this.deleteIn(database, p, o, id),
      end: (commit) =>
        commit
          ? this.resource(v1.FrameType.COMMIT, { transaction: id })
          : this.resource(v1.FrameType.ROLLBACK, { transaction: id }),
    });
  }

  /** Fetches a document and decodes it as UTF-8. */
  async retrieveDocumentText(database: string, path: string): Promise<string> {
    return utf8.decode(await this.retrieveDocument(database, path));
  }

  /** Like {@link retrieveDocumentVersioned}, decoded as UTF-8. */
  async retrieveDocumentTextVersioned(
    database: string,
    path: string,
  ): Promise<{ text: string; version: string }> {
    const { data, version } = await this.retrieveDocumentVersioned(database, path);
    return { text: utf8.decode(data), version };
  }

  /** Runs a query and collects all result items. */
  async query(query: string, options: QueryOptions = {}): Promise<QueryResult> {
    return this.queryIn(query, options, 0n);
  }

  private async queryIn(query: string, options: QueryOptions, transaction: bigint): Promise<QueryResult> {
    const items: ResultItem[] = [];
    const end = await this.run(query, options, (item) => items.push(item), false, transaction);
    return { items, ...end };
  }

  /**
   * The plan the server would run `query` with, as indented text, one
   * operator per line, without running it (decision 58). The text is for
   * people; its wording may change between server versions. Output options
   * are ignored.
   */
  async explain(query: string, options: QueryOptions = {}): Promise<string> {
    const items: ResultItem[] = [];
    await this.run(query, options, (item) => items.push(item), true);
    return items.map((i) => i.text()).join("");
  }

  /** Runs a query with JSON output and returns each item parsed. */
  async queryJson(query: string, options: Omit<QueryOptions, "output"> = {}): Promise<unknown[]> {
    const result = await this.query(query, { ...options, output: "json" });
    return result.items.map((i) => i.json());
  }

  /**
   * Runs a query and yields result items as they arrive. When the query is
   * done, the generator returns its {@link QuerySummary}: `for await`
   * ignores it; call `next()` yourself to read how many documents an
   * update query changed.
   */
  stream(query: string, options: QueryOptions = {}): AsyncGenerator<ResultItem, QuerySummary> {
    return this.streamIn(query, options, 0n);
  }

  private async *streamIn(query: string, options: QueryOptions, transaction: bigint): AsyncGenerator<ResultItem, QuerySummary> {
    const queue: ResultItem[] = [];
    let wake: (() => void) | undefined;
    let finished = false;
    let failure: Error | undefined;
    const done = this.run(query, options, (item) => {
      queue.push(item);
      wake?.();
    }, false, transaction).then(
      (summary) => {
        finished = true;
        wake?.();
        return summary;
      },
      (e: Error) => {
        failure = e;
        wake?.();
      },
    );
    for (;;) {
      const item = queue.shift();
      if (item) {
        yield item;
        continue;
      }
      if (failure) throw failure;
      if (finished) break;
      await new Promise<void>((r) => (wake = r));
      wake = undefined;
    }
    return (await done)!;
  }

  private run(
    query: string,
    options: QueryOptions,
    onItem: (item: ResultItem) => void,
    explain = false,
    transaction = 0n,
  ): Promise<QuerySummary> {
    return new Promise((resolve, reject) => {
      if (options.signal?.aborted) return reject(options.signal.reason);
      let pending: { kind: number; typeName: string; parts: Uint8Array[] } | undefined;
      let onAbort: (() => void) | undefined;
      const cleanup = () => {
        if (onAbort) options.signal?.removeEventListener("abort", onAbort);
      };
      const id = this.request(v1.FrameType.EXECUTE, { ...executeInit(query, options), explain, transaction }, {
        onFrame: (f) => {
          if (f.type === v1.FrameType.RESULT_CHUNK) {
            for (const piece of (f.message as v1.ResultChunk).items) {
              pending ??= { kind: piece.kind, typeName: piece.typeName, parts: [] };
              pending.parts.push(piece.data);
              if (!piece.continued) {
                onItem(new ResultItem(KINDS[pending.kind] ?? "unknown", pending.typeName || undefined, concat(pending.parts)));
                pending = undefined;
              }
            }
            return false;
          }
          if (f.type === v1.FrameType.RESULT_END) {
            cleanup();
            const end = f.message as v1.ResultEnd;
            resolve({
              itemCount: Number(end.itemCount),
              elapsedMicros: Number(end.elapsedMicros),
              documentsChanged: Number(end.documentsChanged),
            });
            return true;
          }
          return false;
        },
        onError: (e) => {
          cleanup();
          reject(e);
        },
      });
      if (options.signal) {
        onAbort = () => {
          if (this.handlers.has(id) && !this.closedWith) this.send(id, v1.FrameType.CANCEL, {});
        };
        options.signal.addEventListener("abort", onAbort, { once: true });
      }
    });
  }

  /**
   * Runs an XSLT stylesheet on the server and collects its results: the
   * principal result first, then each `xsl:result-document`. Nothing is
   * stored (decision `transform-request`). Needs protocol 1.1.
   */
  transform(stylesheet: TransformDocument, options: TransformOptions = {}): Promise<TransformResult[]> {
    const v = this.welcome?.version;
    if (v && v.major === 1 && v.minor < TRANSFORM_MINOR) {
      return Promise.reject(
        new Error(`the server speaks protocol ${v.major}.${v.minor}, which cannot run stylesheets; it needs 1.${TRANSFORM_MINOR}`),
      );
    }
    const signal = options.signal;
    return new Promise((resolve, reject) => {
      if (signal?.aborted) return reject(signal.reason);
      const results: TransformResult[] = [];
      let pending: { head: v1.TransformOutput; parts: Uint8Array[] } | undefined;
      let onAbort: (() => void) | undefined;
      const cleanup = () => {
        if (onAbort) signal?.removeEventListener("abort", onAbort);
      };
      const bytes = (t: string | Uint8Array | undefined) =>
        t === undefined ? new Uint8Array() : typeof t === "string" ? new TextEncoder().encode(t) : t;
      const source = options.source ?? {};
      const id = this.request(
        v1.FrameType.TRANSFORM,
        {
          stylesheetDatabase: stylesheet.database ?? "",
          stylesheetPath: stylesheet.path ?? "",
          stylesheetText: bytes(stylesheet.text),
          sourceDatabase: source.database ?? "",
          sourcePath: source.path ?? "",
          sourceText: bytes(source.text),
          parameters: Object.entries(options.parameters ?? {}).map(([name, value]) => ({
            ...variableName(name),
            value: { items: (Array.isArray(value) ? value : [value]).map(valueItem) },
          })),
          initialTemplate: options.initialTemplate ?? "",
          initialMode: options.initialMode ?? "",
          timeoutMs: options.timeoutMs ?? 0,
          assertions: options.assertions ?? false,
          cores: options.cores ?? 0,
        },
        {
          onFrame: (f) => {
            if (f.type === v1.FrameType.TRANSFORM_MESSAGE) {
              options.onMessage?.((f.message as v1.TransformMessage).text);
              return false;
            }
            if (f.type === v1.FrameType.TRANSFORM_OUTPUT) {
              const o = f.message as v1.TransformOutput;
              pending ??= { head: o, parts: [] };
              pending.parts.push(o.data);
              if (!o.continued) {
                const data = concat(pending.parts);
                const h = pending.head;
                results.push({
                  href: h.href,
                  method: h.method,
                  mediaType: h.mediaType,
                  encoding: h.encoding,
                  data,
                  text: () => utf8.decode(data),
                });
                pending = undefined;
              }
              return false;
            }
            if (f.type === v1.FrameType.RESULT_END) {
              cleanup();
              resolve(results);
              return true;
            }
            return false;
          },
          onError: (e) => {
            cleanup();
            reject(e);
          },
        },
      );
      if (signal) {
        onAbort = () => {
          if (this.handlers.has(id) && !this.closedWith) this.send(id, v1.FrameType.CANCEL, {});
        };
        signal.addEventListener("abort", onAbort, { once: true });
      }
    });
  }

  /** Says goodbye and closes the connection. */
  close(): void {
    if (!this.closedWith) {
      try {
        this.send(0, v1.FrameType.GOODBYE, { reason: v1.GoodbyeReason.NORMAL });
      } catch {
        // Already closing.
      }
    }
    this.fail(new ConnectionClosedError());
    this.transport.close();
  }
}

function concat(parts: Uint8Array[]): Uint8Array {
  if (parts.length === 1) return parts[0]!;
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

function toError(e: v1.Error): UrdrError {
  return new UrdrError(e.namespaceUri, e.prefix, e.localName, e.message, e.span, e.fatal);
}

function valueItem(v: VariableItem): MessageInitShape<typeof v1.ValueItemSchema> {
  if (typeof v === "string") return { kind: { case: "string", value: v } };
  if (typeof v === "boolean") return { kind: { case: "boolean", value: v } };
  if (typeof v === "bigint") return { kind: { case: "integer", value: v } };
  if (typeof v === "number") {
    return Number.isSafeInteger(v)
      ? { kind: { case: "integer", value: BigInt(v) } }
      : { kind: { case: "double", value: v } };
  }
  if ("xml" in v) return { kind: { case: "xml", value: v.xml } };
  if ("json" in v) return { kind: { case: "json", value: v.json } };
  return { kind: { case: "atomic", value: { typeName: v.type, lexical: v.lexical } } };
}

function executeInit(query: string, o: QueryOptions): MessageInitShape<typeof v1.ExecuteSchema> {
  return {
    query,
    language: o.language === "xpath" ? v1.QueryLanguage.XPATH : v1.QueryLanguage.XQUERY,
    languageVersion: o.languageVersion ?? "",
    variables: Object.entries(o.variables ?? {}).map(([name, value]) => ({
      ...variableName(name),
      value: { items: (Array.isArray(value) ? value : [value]).map(valueItem) },
    })),
    output: {
      method: o.output === undefined ? v1.OutputMethod.UNSPECIFIED : OUTPUT[o.output],
      parameters: Object.entries(o.parameters ?? {}).map(([name, value]) => ({ name, value })),
    },
    timeoutMs: o.timeoutMs ?? 0,
    cores: o.cores ?? 0,
    contextDatabase: o.context?.database ?? "",
    contextPath: o.context?.path ?? "",
  };
}

/** What a {@link Transaction} asks its client to do, with its id. */
/** A stored XML document or binary resource, as {@link Client.retrieve} gives it. */
export interface Retrieved {
  /** Its bytes, exactly as stored. */
  data: Uint8Array;
  /** Its version, for a later `expectedVersion`. */
  version: string;
  /** Which it is; undefined from a server before protocol 1.6. */
  kind?: "xml" | "binary";
}

function resourceKind(kind: v1.ResourceKind): "xml" | "binary" | undefined {
  if (kind === v1.ResourceKind.BINARY) return "binary";
  if (kind === v1.ResourceKind.XML) return "xml";
  return undefined;
}

interface TransactionSteps {
  query(query: string, options: QueryOptions): Promise<QueryResult>;
  stream(query: string, options: QueryOptions): AsyncGenerator<ResultItem, QuerySummary>;
  store(path: string, content: string | Uint8Array, options: { mode?: StoreMode; expectedVersion?: string }): Promise<string>;
  storeBinary(path: string, content: string | Uint8Array, options: { mode?: StoreMode; expectedVersion?: string }): Promise<string>;
  retrieve(path: string): Promise<Retrieved>;
  list(path: string): Promise<Listing>;
  remove(path: string, options: { expectedVersion?: string }): Promise<void>;
  end(commit: boolean): Promise<void>;
}

/**
 * A transaction on one database, open across requests (protocol 1.2),
 * from {@link Client.begin}. Its steps see each other's changes and run
 * one at a time in the order they were sent; nobody else sees them until
 * {@link commit} saves them all at once. {@link rollback} throws them away.
 *
 * ```ts
 * const tx = await db.begin("dict");
 * try {
 *   await tx.storeDocument("entries/fire.xml", "<entry/>", { mode: "create" });
 *   await tx.query("delete node doc('dict/entries/water.xml')//sense[2]");
 *   await tx.commit();
 * } catch (e) {
 *   await tx.rollback();
 *   throw e;
 * }
 * ```
 *
 * When another transaction changed a document first, the step rejects
 * with `urdr:TXN0001` ({@link UrdrError.isWriteConflict}) and the whole
 * transaction is rolled back: begin again and retry.
 */
export class Transaction {
  /** @internal */
  constructor(
    /** The connection the transaction belongs to. */
    readonly client: Client,
    /** The id the server gave the transaction. */
    readonly id: bigint,
    /** The database the transaction is on. */
    readonly database: string,
    private readonly steps: TransactionSteps,
  ) {}

  /**
   * Runs a query in the transaction: it reads the database as the
   * transaction sees it, and an update query's changes join the
   * transaction. It cannot change other databases (`urdr:TXN0002`).
   */
  query(query: string, options: QueryOptions = {}): Promise<QueryResult> {
    return this.steps.query(query, options);
  }

  /**
   * Runs a query in the transaction and yields its items as they arrive,
   * like {@link Client.stream}; the generator returns the run's summary.
   */
  stream(query: string, options: QueryOptions = {}): AsyncGenerator<ResultItem, QuerySummary> {
    return this.steps.stream(query, options);
  }

  /** Runs a query with JSON output in the transaction; each item parsed. */
  async queryJson(query: string, options: Omit<QueryOptions, "output"> = {}): Promise<unknown[]> {
    const result = await this.query(query, { ...options, output: "json" });
    return result.items.map((i) => i.json());
  }

  /** Stores an XML document in the transaction; resolves with its new version. */
  storeDocument(
    path: string,
    content: string | Uint8Array,
    options: { mode?: StoreMode; expectedVersion?: string } = {},
  ): Promise<string> {
    return this.steps.store(path, content, options);
  }

  /** Stores a binary resource in the transaction, as {@link Client.storeBinary}. */
  storeBinary(
    path: string,
    content: string | Uint8Array,
    options: { mode?: StoreMode; expectedVersion?: string } = {},
  ): Promise<string> {
    return this.steps.storeBinary(path, content, options);
  }

  /** An XML document or binary resource as the transaction sees it, as {@link Client.retrieve}. */
  retrieve(path: string): Promise<Retrieved> {
    return this.steps.retrieve(path);
  }

  /** A document as the transaction sees it. */
  async retrieveDocument(path: string): Promise<Uint8Array> {
    return (await this.steps.retrieve(path)).data;
  }

  /** A document as the transaction sees it, with its version. */
  retrieveDocumentVersioned(path: string): Promise<{ data: Uint8Array; version: string }> {
    return this.steps.retrieve(path);
  }

  /** A document as the transaction sees it, decoded as UTF-8. */
  async retrieveDocumentText(path: string): Promise<string> {
    return utf8.decode(await this.retrieveDocument(path));
  }

  /**
   * What is directly in collection `path` as the transaction sees it, or
   * the database's top-level collections for an empty `path`, as
   * {@link Client.listCollection} (protocol 1.18). With {@link retrieve}
   * it reads the whole database as it was when the transaction began, as
   * an export does (decision `xml-export`). Rejects on a server older than
   * 1.18, which would list what is committed now instead.
   */
  listCollection(path = ""): Promise<Listing> {
    return this.steps.list(path);
  }

  /** Deletes a document in the transaction. */
  deleteDocument(path: string, options: { expectedVersion?: string } = {}): Promise<void> {
    return this.steps.remove(path, options);
  }

  /**
   * Saves every step at once; when it resolves, the changes are durable.
   * Either way the transaction is over. Rejects with `urdr:TXN0003` if it
   * was over already: a step that failed while writing, or the server's
   * idle timeout, rolled it back.
   */
  commit(): Promise<void> {
    return this.steps.end(true);
  }

  /** Throws every step away. Resolves also when the transaction is over already. */
  rollback(): Promise<void> {
    return this.steps.end(false);
  }
}
