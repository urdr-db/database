/**
 * Connecting over WebSocket (spec/protocol §1 "WebSocket"), for browsers.
 * Works wherever a standard `WebSocket` is available, including Node.js 22.
 */
import { Client, type Credentials, type Transport, withinConnectTimeout } from "./client.js";

/** WebSocket subprotocol of Ratatoskr 1. */
export const SUBPROTOCOL = "ratatoskr.v1";
/** Path of the server's WebSocket endpoint. */
export const WEBSOCKET_PATH = "/ratatoskr";

export interface WebSocketConnectOptions extends Credentials {
  /**
   * The server's WebSocket endpoint, such as `wss://db.example.org:7878/ratatoskr`.
   * A URL without a path gets `/ratatoskr`.
   */
  url: string | URL;
  /** Largest frame payload this client accepts; 16 MiB by default. */
  maxFrameSize?: number;
  /**
   * Opens the socket in place of the standard `WebSocket` constructor, for
   * hosts that connect another way, such as a desktop app whose native
   * code holds the connection. It gets the endpoint and the subprotocol and
   * returns an object that behaves as a `WebSocket` does: `binaryType`,
   * `protocol`, `url`, `send`, `close` and the `onopen`, `onmessage`,
   * `onerror` and `onclose` handlers.
   */
  openSocket?: (url: URL, protocol: string) => WebSocket;
}

class WebSocketTransport implements Transport {
  // A browser cannot reach the TLS keying material, so the login uses
  // SCRAM-SHA-256 without channel binding.
  readonly channelBinding = undefined;

  constructor(private readonly socket: WebSocket) {}

  start(onData: (bytes: Uint8Array) => void, onClose: (error?: Error) => void): void {
    let closed = false;
    const close = (error?: Error) => {
      if (closed) return;
      closed = true;
      onClose(error);
    };
    this.socket.onmessage = (event: MessageEvent) => {
      if (event.data instanceof ArrayBuffer) {
        onData(new Uint8Array(event.data));
      } else {
        // The server sends binary messages only.
        close(new Error("unexpected text message from the server"));
        this.socket.close();
      }
    };
    this.socket.onerror = () => close(new Error("WebSocket error"));
    this.socket.onclose = () => close();
  }

  write(bytes: Uint8Array): void {
    // Each frame is one binary message.
    this.socket.send(bytes);
  }

  close(): void {
    this.socket.close();
  }
}

/** The endpoint URL: `/ratatoskr` when `url` names no path. */
export function websocketUrl(url: string | URL): URL {
  const u = new URL(url);
  if (u.protocol !== "wss:" && u.protocol !== "ws:") {
    throw new Error(`not a WebSocket URL: ${u.href}`);
  }
  if (u.pathname === "/" || u.pathname === "") u.pathname = WEBSOCKET_PATH;
  return u;
}

/** Opens a WebSocket to the server and logs in with SCRAM-SHA-256. */
export async function connectWebSocket(options: WebSocketConnectOptions): Promise<Client> {
  const url = websocketUrl(options.url);
  const socket = options.openSocket ? options.openSocket(url, SUBPROTOCOL) : new WebSocket(url, SUBPROTOCOL);
  socket.binaryType = "arraybuffer";
  const work = (async () => {
    await new Promise<void>((resolve, reject) => {
      socket.onopen = () => resolve();
      socket.onerror = () => reject(new Error(`cannot open WebSocket to ${socket.url}`));
      socket.onclose = (e: CloseEvent) => reject(new Error(`WebSocket to ${socket.url} closed (${e.code})`));
    });
    if (socket.protocol !== SUBPROTOCOL) {
      socket.close();
      throw new Error(`server chose WebSocket subprotocol ${JSON.stringify(socket.protocol)}, not ${SUBPROTOCOL}`);
    }
    return Client.open(new WebSocketTransport(socket), options, options.maxFrameSize);
  })();
  return withinConnectTimeout(options.connectTimeoutMs, socket.url, work, () => socket.close());
}
