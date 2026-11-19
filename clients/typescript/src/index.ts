/**
 * TypeScript client for the Urdr XML database (Node.js).
 *
 * ```ts
 * import { connect } from "@urdr/client";
 * const db = await connect({ host: "localhost", username: "admin", password, ca });
 * await db.createDatabase("dict");
 * await db.createCollection("dict", "haller");
 * await db.storeDocument("dict", "haller/1.xml", xml);
 * const values = await db.queryJson("//entry/@num/string()", {
 *   context: { database: "dict", path: "haller/1.xml" },
 * });
 * db.close();
 * ```
 */
export * from "./frame.js";
export * from "./errors.js";
export {
  ScramClient,
  ScramError,
  SCRAM_SHA_256,
  SCRAM_SHA_256_PLUS,
  MIN_PASSWORD_LENGTH,
  deriveCredential,
  scramCredential,
  type ScramCredential,
} from "./scram.js";
export {
  Client,
  CLIENT_NAME,
  CLIENT_VERSION,
  ResultItem,
  type Credentials,
  type DocumentRef,
  type Grant,
  type GrantHolder,
  type ItemKind,
  type OutputMethod,
  type QueryOptions,
  type QueryResult,
  type RoleInfo,
  type StoreMode,
  type Transport,
  type UserInfo,
  type VariableItem,
  type VariableValue,
} from "./client.js";
export { connect, ALPN, DEFAULT_PORT, type ConnectOptions } from "./node.js";
