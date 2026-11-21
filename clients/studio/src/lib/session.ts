import { connectWebSocket, type Client } from "@urdr/client";
import { begin, failure, logged } from "./requests";
import { serverUrl } from "./servers";

export interface Session {
  client: Client;
  name: string;
  address: string;
  user: string;
  /** The server's colour, from its saved entry. */
  color: string;
}

/** Opens a connection and logs in; rejects with the server's error. */
export async function openSession(name: string, address: string, user: string, password: string, color: string): Promise<Session> {
  const end = begin({ action: "Log in", detail: `${user} at ${address.trim()}` });
  try {
    const client = await connectWebSocket({ url: serverUrl(address), username: user, password });
    end({ outcome: "ok" });
    return { client: logged(client), name, address, user, color };
  } catch (e) {
    end({ ...failure(e), error: describeError(e) });
    throw e;
  }
}

/** A readable message for anything a connection attempt throws. */
export function describeError(e: unknown): string {
  if (e instanceof Error) return e.message;
  if (typeof Event !== "undefined" && e instanceof Event) return "the server could not be reached";
  return String(e);
}
