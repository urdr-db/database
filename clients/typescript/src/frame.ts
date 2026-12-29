/**
 * Ratatoskr frame codec. The frame header is defined in
 * `spec/protocol/README.md`; message bodies are generated from
 * `spec/protocol/proto` into `src/gen` (run `npm run generate`).
 */
import { create, fromBinary, toBinary } from "@bufbuild/protobuf";
import type { DescMessage, MessageInitShape, MessageShape } from "@bufbuild/protobuf";
import * as v1 from "./gen/urdr/ratatoskr/v1/ratatoskr_pb.js";

export { v1 };

/** Bytes of header after the length prefix: type, flags, request id. */
export const HEADER_LEN = 6;
/** Bytes of the big-endian length prefix. */
export const LENGTH_PREFIX_LEN = 4;
/** Payload limit when the peer announces none: 16 MiB. */
export const DEFAULT_MAX_FRAME_SIZE = 16 * 1024 * 1024;
/** Payload limit before the handshake has negotiated one: 64 KiB. */
export const HANDSHAKE_MAX_FRAME_SIZE = 64 * 1024;
/**
 * The highest protocol version this client implements. Minor 1 added
 * document versions (decision `conditional-store`) and `Validate`
 * (decision `validate-request`); minor 2 added transactions; minor 3
 * added `ReadMetrics` (decision `server-metrics`); minor 4 added
 * `ManageSchemas` (decision `schema-sources`); minor 5 added
 * `DescribeSchema` (decision `describe-schema`); minor 6 added binary
 * resources to `StoreDocument` and `RetrieveDocument` (decision
 * `binary-store`); minor 7 has `Validate` check RELAX NG, Schematron and
 * DTD hints too, with each issue's language and severity (decision
 * `validate-request`); minor 8 added schemas on plain `http:` after the
 * user agrees: `allowHttp` and `httpSchemas` (decision `schema-sources`);
 * minor 9 added login tokens: `CreateToken`, `RevokeToken` and the `TOKEN`
 * login (decision `login-tokens`); minor 10 added index administration:
 * `CreateRangeIndex`, `DropRangeIndex`, `SetCollectionSettings` and range
 * indexes in `IndexList` (decision `index-admin`); minor 12 added
 * `TransformMessage` and `Transform.assertions` (decision
 * `transform-request`); minor 13 added HTTP API requests in the server
 * log: `ServerLogEntry.transport` and the `http_*` fields (decision
 * `http-scope`); minor 14 added full-text lemmas
 * (`CreateFullTextIndex.lemmas`); minor 15 added `ManageSandbox` and
 * `SandboxState`, the folders and hosts queries may reach (work package
 * P1-21); minor 16 added `Execute.cores` and `Transform.cores`, the
 * threads one request may use (decision `query-cores`); minor 17 added
 * `ManageLimits` and `LimitsState`, the limit administrators set while the
 * server runs (decision `kept-limits`); minor 18 added
 * `ListCollection.transaction`, listing as an open transaction sees the
 * database (decision `xml-export`); minor 19 added `TransferBackup` and
 * `BackupTransfer`, which copy a backup's files to a client and back
 * (decision `backup-transfer`); minor 20 added the server's health to
 * `Metrics`: disks, memory, and each database's log and whether it takes
 * changes (decision `server-metrics`); minor 21 added `CheckIndexes` and
 * `IndexesChecked`, which compare a database's indexes with its documents
 * (decision `index-check`).
 */
export const PROTOCOL_VERSION = { major: 1, minor: 21 } as const;
/**
 * The first minor version whose servers honour `expectedVersion`; an older
 * server ignores it, so the client refuses to send it there.
 */
export const CONDITIONAL_STORE_MINOR = 1;
/**
 * The first minor version of major 1 whose servers know `Transform`. An
 * older server ends the connection over a frame type it does not know.
 */
export const TRANSFORM_MINOR = 1;
/** The minor version of protocol 1 that added `Validate`; the client sends
 * it only from this version on. */
export const VALIDATE_MINOR = 1;
/**
 * The first minor version of major 1 whose servers know transactions
 * (`Begin`, `Commit`, `Rollback` and the `transaction` field of steps). An
 * older server ends the connection over the new frame types and ignores the
 * field, so the client uses neither there.
 */
export const TRANSACTIONS_MINOR = 2;
/**
 * The first minor version of major 1 whose servers know `ReadMetrics`. An
 * older server ends the connection over a frame type it does not know.
 */
export const METRICS_MINOR = 3;
/**
 * The first minor version of major 1 whose servers know `ManageSchemas`.
 * An older server ends the connection over a frame type it does not know.
 */
export const SCHEMAS_MINOR = 4;
/**
 * The first minor version of major 1 whose servers know `DescribeSchema`.
 * An older server ends the connection over a frame type it does not know.
 */
export const DESCRIBE_SCHEMA_MINOR = 5;
/**
 * The first minor version of major 1 whose servers store and retrieve
 * binary resources. An older server ignores `StoreDocument.kind` and would
 * parse the bytes as XML, so the client refuses to store one there.
 */
export const BINARY_STORE_MINOR = 6;
/**
 * The first minor version of major 1 whose servers check `Validate`
 * against RELAX NG, Schematron and DTD hints too. An older server checks
 * XML Schema only.
 */
export const VALIDATE_LANGUAGES_MINOR = 7;
/**
 * The first minor version of major 1 whose servers download schemas on
 * plain `http:` when `allowHttp` says the user agreed. An older server
 * ignores it.
 */
export const HTTP_SCHEMAS_MINOR = 8;
/**
 * The first minor version of major 1 whose servers offer the `TOKEN` login
 * and know `CreateToken` and `RevokeToken`. An older server ends the
 * connection over a frame type it does not know.
 */
export const TOKENS_MINOR = 9;
/**
 * The first minor version of major 1 whose servers know `CreateRangeIndex`,
 * `DropRangeIndex` and `SetCollectionSettings`, and list range indexes. An
 * older server ends the connection over a frame type it does not know.
 */
export const INDEX_ADMIN_MINOR = 10;
/**
 * The first minor version of major 1 whose servers send `TransformMessage`
 * frames and honour `Transform.assertions`. An older server ignores
 * `assertions` and sends no messages.
 */
export const TRANSFORM_MESSAGES_MINOR = 12;

/**
 * The first minor version of major 1 whose servers write HTTP API requests
 * to the server log, marked by `ServerLogEntry.transport` (decision
 * `http-scope`).
 */
export const HTTP_LOG_MINOR = 13;

/**
 * The first minor version of major 1 whose servers build full-text
 * indexes with lemmas (`CreateFullTextIndex.lemmas`, work package FT-07).
 * An older server ignores the field.
 */
export const FULLTEXT_LEMMAS_MINOR = 14;

/**
 * The first minor version of major 1 whose servers know `ManageSandbox`:
 * listing, opening and closing the folders and hosts queries may reach. An
 * older server ends the connection over a frame type it does not know.
 */
export const SANDBOX_MINOR = 15;

/**
 * The first minor version of major 1 whose servers honour `Execute.cores`
 * and `Transform.cores` (decision `query-cores`). An older server ignores
 * them and runs the request on one thread, with the same result.
 */
export const QUERY_CORES_MINOR = 16;

/**
 * The first minor version of major 1 whose servers know `ManageLimits`:
 * reading and setting the most threads one query may use (decision
 * `kept-limits`). An older server ends the connection over a frame type it
 * does not know.
 */
export const LIMITS_MINOR = 17;

/**
 * The first minor version of major 1 whose servers honour
 * `ListCollection.transaction` (decision `xml-export`). An older server
 * ignores it and lists what is committed now.
 */
export const LIST_IN_TRANSACTION_MINOR = 18;

/**
 * The first minor version of major 1 whose servers know `TransferBackup`:
 * copying a backup's files to a client and back (decision
 * `backup-transfer`). An older server ends the connection over a frame
 * type it does not know.
 */
export const BACKUP_TRANSFER_MINOR = 19;

/**
 * The first minor version of major 1 whose servers know `CheckIndexes`:
 * comparing a database's indexes with its documents (decision
 * `index-check`). An older server ends the connection over a frame type it
 * does not know.
 */
export const CHECK_INDEXES_MINOR = 21;

/** Message schema for each frame type. */
export const MESSAGE_SCHEMAS = {
  [v1.FrameType.HELLO]: v1.HelloSchema,
  [v1.FrameType.WELCOME]: v1.WelcomeSchema,
  [v1.FrameType.AUTH_START]: v1.AuthStartSchema,
  [v1.FrameType.AUTH_CHALLENGE]: v1.AuthChallengeSchema,
  [v1.FrameType.AUTH_RESPONSE]: v1.AuthResponseSchema,
  [v1.FrameType.READY]: v1.ReadySchema,
  [v1.FrameType.GOODBYE]: v1.GoodbyeSchema,
  [v1.FrameType.EXECUTE]: v1.ExecuteSchema,
  [v1.FrameType.RESULT_CHUNK]: v1.ResultChunkSchema,
  [v1.FrameType.RESULT_END]: v1.ResultEndSchema,
  [v1.FrameType.CANCEL]: v1.CancelSchema,
  [v1.FrameType.TRANSFORM]: v1.TransformSchema,
  [v1.FrameType.TRANSFORM_OUTPUT]: v1.TransformOutputSchema,
  [v1.FrameType.TRANSFORM_MESSAGE]: v1.TransformMessageSchema,
  [v1.FrameType.BEGIN]: v1.BeginSchema,
  [v1.FrameType.TRANSACTION_BEGUN]: v1.TransactionBegunSchema,
  [v1.FrameType.COMMIT]: v1.CommitSchema,
  [v1.FrameType.ROLLBACK]: v1.RollbackSchema,
  [v1.FrameType.CREATE_DATABASE]: v1.CreateDatabaseSchema,
  [v1.FrameType.DROP_DATABASE]: v1.DropDatabaseSchema,
  [v1.FrameType.CREATE_COLLECTION]: v1.CreateCollectionSchema,
  [v1.FrameType.DROP_COLLECTION]: v1.DropCollectionSchema,
  [v1.FrameType.STORE_DOCUMENT]: v1.StoreDocumentSchema,
  [v1.FrameType.RETRIEVE_DOCUMENT]: v1.RetrieveDocumentSchema,
  [v1.FrameType.DELETE_DOCUMENT]: v1.DeleteDocumentSchema,
  [v1.FrameType.DOCUMENT_DATA]: v1.DocumentDataSchema,
  [v1.FrameType.RESOURCE_DONE]: v1.ResourceDoneSchema,
  [v1.FrameType.COMPACT_DATABASE]: v1.CompactDatabaseSchema,
  [v1.FrameType.DATABASE_COMPACTED]: v1.DatabaseCompactedSchema,
  [v1.FrameType.CREATE_FULL_TEXT_INDEX]: v1.CreateFullTextIndexSchema,
  [v1.FrameType.DROP_FULL_TEXT_INDEX]: v1.DropFullTextIndexSchema,
  [v1.FrameType.LIST_DATABASES]: v1.ListDatabasesSchema,
  [v1.FrameType.LIST_COLLECTION]: v1.ListCollectionSchema,
  [v1.FrameType.RESOURCE_LIST]: v1.ResourceListSchema,
  [v1.FrameType.CREATE_USER]: v1.CreateUserSchema,
  [v1.FrameType.DROP_USER]: v1.DropUserSchema,
  [v1.FrameType.SET_CREDENTIAL]: v1.SetCredentialSchema,
  [v1.FrameType.CREATE_ROLE]: v1.CreateRoleSchema,
  [v1.FrameType.DROP_ROLE]: v1.DropRoleSchema,
  [v1.FrameType.ADD_ROLE]: v1.AddRoleSchema,
  [v1.FrameType.REMOVE_ROLE]: v1.RemoveRoleSchema,
  [v1.FrameType.GRANT]: v1.GrantSchema,
  [v1.FrameType.REVOKE]: v1.RevokeSchema,
  [v1.FrameType.LIST_USERS]: v1.ListUsersSchema,
  [v1.FrameType.USER_LIST]: v1.UserListSchema,
  [v1.FrameType.LIST_ROLES]: v1.ListRolesSchema,
  [v1.FrameType.ROLE_LIST]: v1.RoleListSchema,
  [v1.FrameType.SHOW_PRIVILEGES]: v1.ShowPrivilegesSchema,
  [v1.FrameType.PRIVILEGES]: v1.PrivilegesSchema,
  [v1.FrameType.BACKUP_DATABASE]: v1.BackupDatabaseSchema,
  [v1.FrameType.DATABASE_BACKED_UP]: v1.DatabaseBackedUpSchema,
  [v1.FrameType.LIST_BACKUPS]: v1.ListBackupsSchema,
  [v1.FrameType.BACKUP_LIST]: v1.BackupListSchema,
  [v1.FrameType.RESTORE_DATABASE]: v1.RestoreDatabaseSchema,
  [v1.FrameType.DELETE_BACKUP]: v1.DeleteBackupSchema,
  [v1.FrameType.DEFER_VALUE_INDEX]: v1.DeferValueIndexSchema,
  [v1.FrameType.BUILD_VALUE_INDEXES]: v1.BuildValueIndexesSchema,
  [v1.FrameType.LIST_INDEXES]: v1.ListIndexesSchema,
  [v1.FrameType.INDEX_LIST]: v1.IndexListSchema,
  [v1.FrameType.READ_SERVER_LOG]: v1.ReadServerLogSchema,
  [v1.FrameType.SERVER_LOG]: v1.ServerLogSchema,
  [v1.FrameType.READ_METRICS]: v1.ReadMetricsSchema,
  [v1.FrameType.METRICS]: v1.MetricsSchema,
  [v1.FrameType.MANAGE_SCHEMAS]: v1.ManageSchemasSchema,
  [v1.FrameType.SCHEMA_STATE]: v1.SchemaStateSchema,
  [v1.FrameType.MANAGE_SANDBOX]: v1.ManageSandboxSchema,
  [v1.FrameType.SANDBOX_STATE]: v1.SandboxStateSchema,
  [v1.FrameType.MANAGE_LIMITS]: v1.ManageLimitsSchema,
  [v1.FrameType.LIMITS_STATE]: v1.LimitsStateSchema,
  [v1.FrameType.TRANSFER_BACKUP]: v1.TransferBackupSchema,
  [v1.FrameType.BACKUP_TRANSFER]: v1.BackupTransferSchema,
  [v1.FrameType.CHECK_INDEXES]: v1.CheckIndexesSchema,
  [v1.FrameType.INDEXES_CHECKED]: v1.IndexesCheckedSchema,
  [v1.FrameType.DESCRIBE_SCHEMA]: v1.DescribeSchemaSchema,
  [v1.FrameType.SCHEMA_OUTLINE]: v1.SchemaOutlineSchema,
  [v1.FrameType.CREATE_TOKEN]: v1.CreateTokenSchema,
  [v1.FrameType.TOKEN]: v1.TokenSchema,
  [v1.FrameType.REVOKE_TOKEN]: v1.RevokeTokenSchema,
  [v1.FrameType.CREATE_RANGE_INDEX]: v1.CreateRangeIndexSchema,
  [v1.FrameType.DROP_RANGE_INDEX]: v1.DropRangeIndexSchema,
  [v1.FrameType.SET_COLLECTION_SETTINGS]: v1.SetCollectionSettingsSchema,
  [v1.FrameType.VALIDATE]: v1.ValidateSchema,
  [v1.FrameType.VALIDATION_REPORT]: v1.ValidationReportSchema,
  [v1.FrameType.ERROR]: v1.ErrorSchema,
} as const;

type Schemas = typeof MESSAGE_SCHEMAS;
/** A frame type that carries a message. */
export type MessageFrameType = keyof Schemas;

/** A decoded frame. `message` matches `type`. */
export type Frame = {
  [T in MessageFrameType]: {
    type: T;
    flags: number;
    requestId: number;
    message: MessageShape<Schemas[T]>;
  };
}[MessageFrameType];

/** Error codes in the `urn:urdr:errors` namespace for frame problems. */
export type ProtocolErrorCode = "PROT0002" | "PROT0003" | "PROT0004";

export class ProtocolError extends Error {
  constructor(
    readonly code: ProtocolErrorCode,
    message: string,
  ) {
    super(message);
    this.name = "ProtocolError";
  }
}

function schemaFor(type: number): DescMessage {
  const schema = (MESSAGE_SCHEMAS as Record<number, DescMessage | undefined>)[type];
  if (schema === undefined) {
    throw new ProtocolError("PROT0003", `unknown frame type ${type}`);
  }
  return schema;
}

/** Encodes a frame. Throws if the payload exceeds `maxPayload`. */
export function encodeFrame(frame: Frame, maxPayload: number = DEFAULT_MAX_FRAME_SIZE): Uint8Array {
  const payload = toBinary(schemaFor(frame.type), frame.message);
  if (payload.length > maxPayload) {
    throw new ProtocolError(
      "PROT0004",
      `frame payload of ${payload.length} bytes exceeds the limit of ${maxPayload} bytes`,
    );
  }
  const out = new Uint8Array(LENGTH_PREFIX_LEN + HEADER_LEN + payload.length);
  const view = new DataView(out.buffer);
  view.setUint32(0, HEADER_LEN + payload.length);
  view.setUint8(4, frame.type);
  view.setUint8(5, frame.flags);
  view.setUint32(6, frame.requestId);
  out.set(payload, LENGTH_PREFIX_LEN + HEADER_LEN);
  return out;
}

/**
 * Decodes one frame from the start of `buf`. Returns `undefined` if `buf` does
 * not yet hold a whole frame, otherwise the frame and the bytes it used.
 */
export function decodeFrame(
  buf: Uint8Array,
  maxPayload: number = DEFAULT_MAX_FRAME_SIZE,
): { frame: Frame; used: number } | undefined {
  if (buf.length < LENGTH_PREFIX_LEN) return undefined;
  const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  const length = view.getUint32(0);
  if (length < HEADER_LEN) {
    throw new ProtocolError("PROT0002", `frame length ${length} is shorter than the ${HEADER_LEN}-byte header`);
  }
  const payloadLen = length - HEADER_LEN;
  if (payloadLen > maxPayload) {
    throw new ProtocolError(
      "PROT0004",
      `frame payload of ${payloadLen} bytes exceeds the limit of ${maxPayload} bytes`,
    );
  }
  const used = LENGTH_PREFIX_LEN + length;
  if (buf.length < used) return undefined;
  const type = view.getUint8(4);
  const flags = view.getUint8(5);
  if (flags !== 0) {
    throw new ProtocolError("PROT0003", `reserved frame flags set: 0x${flags.toString(16).padStart(2, "0")}`);
  }
  const requestId = view.getUint32(6);
  const schema = schemaFor(type);
  let message;
  try {
    message = fromBinary(schema, buf.subarray(LENGTH_PREFIX_LEN + HEADER_LEN, used));
  } catch (e) {
    throw new ProtocolError("PROT0002", `malformed payload for frame type ${type}: ${String(e)}`);
  }
  return { frame: { type, flags, requestId, message } as Frame, used };
}

/** Builds a frame with no flags set. */
export function frame<T extends MessageFrameType>(
  type: T,
  requestId: number,
  init?: MessageInitShape<Schemas[T]>,
): Frame {
  const schema: DescMessage = MESSAGE_SCHEMAS[type];
  return { type, flags: 0, requestId, message: create(schema, init as never) } as Frame;
}
