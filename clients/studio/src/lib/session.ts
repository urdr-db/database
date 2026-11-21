import { connectWebSocket, type Client } from "@urdr/client";
import { serverUrl } from "./servers";

export interface Session {
  client: Client;
  name: string;
  address: string;
  user: string;
}

/** Opens a connection and logs in; rejects with the server's error. */
export async function openSession(name: string, address: string, user: string, password: string): Promise<Session> {
  const client = await connectWebSocket({ url: serverUrl(address), username: user, password });
  return { client, name, address, user };
}

/** A readable message for anything a connection attempt throws. */
export function describeError(e: unknown): string {
  if (e instanceof Error) return e.message;
  if (typeof Event !== "undefined" && e instanceof Event) return "the server could not be reached";
  return String(e);
}
