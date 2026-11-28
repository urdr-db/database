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
export * from "./common.js";
export {
  connect,
  downloadBackup,
  exportPath,
  importPath,
  readFolder,
  uploadBackup,
  ALPN,
  DEFAULT_PORT,
  type ConnectOptions,
  type DownloadedBackup,
} from "./node.js";
export { connectWebSocket, websocketUrl, SUBPROTOCOL, WEBSOCKET_PATH, type WebSocketConnectOptions } from "./websocket.js";
