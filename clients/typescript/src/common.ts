/** Everything but the transports: shared by the Node.js and browser entry points. */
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
  type BackupInfo,
  Client,
  CLIENT_NAME,
  CLIENT_VERSION,
  type CollectionIndexes,
  ResultItem,
  type Credentials,
  type DocumentRef,
  type FullTextIndex,
  type Grant,
  type GrantHolder,
  type ItemKind,
  type Listing,
  type OutputMethod,
  type Privileges,
  type QueryOptions,
  type QueryResult,
  type ResourceEntry,
  type RoleInfo,
  type StoreMode,
  type Transport,
  type UserInfo,
  type VariableItem,
  type VariableValue,
} from "./client.js";
