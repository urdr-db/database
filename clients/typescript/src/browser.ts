/**
 * TypeScript client for the Urdr XML database (browsers).
 *
 * ```ts
 * import { connectWebSocket } from "@urdr/client";
 * const db = await connectWebSocket({ url: "wss://db.example.org:7878", username, password });
 * const values = await db.queryJson("//entry/@num/string()", {
 *   context: { database: "dict", path: "haller/1.xml" },
 * });
 * db.close();
 * ```
 *
 * Bundlers pick this entry point through the `browser` condition of the
 * package's `exports`; it does not import any Node.js module.
 */
export * from "./common.js";
export { connectWebSocket, websocketUrl, SUBPROTOCOL, WEBSOCKET_PATH, type WebSocketConnectOptions } from "./websocket.js";
