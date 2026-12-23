/** Everything but the transports: shared by the Node.js and browser entry points. */
export { BUILTIN_FUNCTIONS } from "./functions.js";
export { variableName, type VariableName } from "./names.js";

/** One of the server's built-in functions, as `BUILTIN_FUNCTIONS` lists it. */
export interface BuiltinFunction {
  /** The predeclared prefix of its namespace, such as `fn` or `map`. */
  prefix: string;
  name: string;
  /** Fixed numbers of arguments, below `variadicFrom` if there is one. */
  arities: number[];
  /** The XPath and XQuery version that added it: `1.0`, `3.0`, `3.1` or `4.0`. */
  since: string;
  /** Takes this many arguments or more (`fn:concat`). */
  variadicFrom?: number;
}
export * from "./frame.js";
export * from "./errors.js";
export {
  BACKUP_PIECE,
  BACKUP_PIECES_IN_FLIGHT,
  backupFileParts,
  backupPieces,
  downloadBackupTo,
  uploadBackupFrom,
  type BackupCopied,
  type BackupFileWriter,
  type BackupSink,
  type BackupSource,
} from "./backup.js";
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
  MANIFEST_FORMAT,
  MANIFEST_NAME,
  MANIFEST_VERSION,
  exportFileName,
  exportTo,
  parseManifest,
  type ExportReport,
  type ExportSink,
  type Manifest,
  type ManifestEntry,
  type ManifestFullTextIndex,
  type ManifestIndexes,
  type ManifestRangeIndex,
} from "./export.js";
export {
  BULK_IMPORT_BYTES,
  COMPACT_AFTER_IMPORT_BYTES,
  IMPORT_BINARY_EXTENSIONS,
  IMPORT_XML_EXTENSIONS,
  importKind,
  isExistContents,
  type ImportEntry,
  type ImportOptions,
  type ImportProgress,
  type ImportReport,
} from "./import.js";
export {
  type BackupFile,
  type BackupInfo,
  Client,
  CLIENT_NAME,
  CLIENT_VERSION,
  DEFAULT_CONNECT_TIMEOUT_MS,
  type CollectionIndexes,
  ResultItem,
  type Credentials,
  type LoginToken,
  type DocumentRef,
  type FullTextIndex,
  type RangeIndex,
  type RangeKeyField,
  type RangeKeyType,
  type Grant,
  type GrantHolder,
  type ItemKind,
  type Listing,
  type OutputMethod,
  type Privileges,
  type QueryOptions,
  type QueryResult,
  type QuerySummary,
  type ResourceEntry,
  type Retrieved,
  type RoleInfo,
  type SchemaCopy,
  type SchemaState,
  type LimitsState,
  type OpenFolder,
  type SandboxState,
  type Durations,
  type RequestMetrics,
  type DatabaseMetrics,
  type DiskSpace,
  type ServerMetrics,
  type OutlineAttribute,
  type OutlineElement,
  type SchemaOutline,
  type ServerLog,
  type ServerLogEntry,
  type ServerLogOutcome,
  type StoreMode,
  type TransformDocument,
  type TransformOptions,
  type TransformResult,
  Transaction,
  type Transport,
  type UserInfo,
  type SchemaLanguage,
  type ValidationIssue,
  type ValidationReport,
  type VariableItem,
  type VariableValue,
} from "./client.js";
