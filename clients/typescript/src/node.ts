/** Connecting from Node.js over TLS. */
import * as tls from "node:tls";
import { Client, type Credentials, type Transport } from "./client.js";

/** ALPN protocol id of Ratatoskr 1. */
export const ALPN = "ratatoskr/1";
/** Default server port. */
export const DEFAULT_PORT = 7878;

export interface ConnectOptions extends Credentials {
  host?: string;
  port?: number;
  /**
   * Trusted certificate authorities in PEM form, for a server with a
   * self-signed certificate (its `server.crt`). System CAs otherwise.
   */
  ca?: string | Buffer | Array<string | Buffer>;
  /** Host name to check the certificate against; `host` by default. */
  servername?: string;
  /** Largest frame payload this client accepts; 16 MiB by default. */
  maxFrameSize?: number;
}

class TlsTransport implements Transport {
  readonly channelBinding: Uint8Array | undefined;

  constructor(private readonly socket: tls.TLSSocket) {
    // RFC 9266: 32 bytes from the TLS exporter, empty context.
    this.channelBinding = new Uint8Array(socket.exportKeyingMaterial(32, "EXPORTER-Channel-Binding", Buffer.alloc(0)));
  }

  start(onData: (bytes: Uint8Array) => void, onClose: (error?: Error) => void): void {
    this.socket.on("data", (b: Buffer) => onData(new Uint8Array(b.buffer, b.byteOffset, b.byteLength)));
    this.socket.on("error", (e) => onClose(e));
    this.socket.on("close", () => onClose());
  }

  write(bytes: Uint8Array): void {
    this.socket.write(bytes);
  }

  close(): void {
    this.socket.end();
  }
}

/** Connects over TLS 1.3 and logs in with SCRAM-SHA-256-PLUS. */
export async function connect(options: ConnectOptions): Promise<Client> {
  const host = options.host ?? "localhost";
  const socket = await new Promise<tls.TLSSocket>((resolve, reject) => {
    const s = tls.connect({
      host,
      port: options.port ?? DEFAULT_PORT,
      servername: options.servername ?? host,
      ca: options.ca,
      minVersion: "TLSv1.3",
      ALPNProtocols: [ALPN],
    });
    // Requests are written in pieces and then answered: without this, the
    // last piece of each can wait for the server's delayed acknowledgement
    // (Nagle's algorithm).
    s.setNoDelay(true);
    s.once("secureConnect", () => resolve(s));
    s.once("error", reject);
  });
  if (socket.alpnProtocol && socket.alpnProtocol !== ALPN) {
    socket.destroy();
    throw new Error(`server chose ALPN protocol ${socket.alpnProtocol}, not ${ALPN}`);
  }
  return Client.open(new TlsTransport(socket), options, options.maxFrameSize);
}
