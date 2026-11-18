/**
 * TypeScript client for the Urdr XML database.
 *
 * Pre-alpha: only the Ratatoskr frame codec exists so far. Message types are
 * generated from `spec/protocol` (work package P0-19).
 */
export const CLIENT_VERSION = "0.0.0";

export * from "./frame.js";

export interface ConnectOptions {
  /** Server URL, for example `urdr://localhost:7878` or `wss://host/urdr`. */
  url: string;
  username?: string;
  password?: string;
  token?: string;
}
