/**
 * SCRAM-SHA-256 and SCRAM-SHA-256-PLUS, client side (RFC 5802, RFC 7677),
 * on Web Crypto so the same code runs in Node and browsers.
 *
 * The password never crosses the wire: the client proves it knows it, and
 * checks the server's signature to make sure the server knows it too.
 */

const encoder = new TextEncoder();
const decoder = new TextDecoder();

export const SCRAM_SHA_256 = "SCRAM-SHA-256";
export const SCRAM_SHA_256_PLUS = "SCRAM-SHA-256-PLUS";

function toBase64(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s);
}

function fromBase64(text: string): Uint8Array {
  const s = atob(text);
  const out = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
}

const subtle = (): SubtleCrypto => {
  const s = globalThis.crypto?.subtle;
  if (!s) throw new Error("Web Crypto is not available");
  return s;
};

async function hmac(key: Uint8Array, data: Uint8Array): Promise<Uint8Array> {
  const k = await subtle().importKey("raw", key as BufferSource, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  return new Uint8Array(await subtle().sign("HMAC", k, data as BufferSource));
}

async function sha256(data: Uint8Array): Promise<Uint8Array> {
  return new Uint8Array(await subtle().digest("SHA-256", data as BufferSource));
}

async function saltedPassword(password: string, salt: Uint8Array, iterations: number): Promise<Uint8Array> {
  const k = await subtle().importKey("raw", encoder.encode(password) as BufferSource, "PBKDF2", false, ["deriveBits"]);
  const bits = await subtle().deriveBits(
    { name: "PBKDF2", hash: "SHA-256", salt: salt as BufferSource, iterations },
    k,
    256,
  );
  return new Uint8Array(bits);
}

function xor(a: Uint8Array, b: Uint8Array): Uint8Array {
  const out = new Uint8Array(a.length);
  for (let i = 0; i < a.length; i++) out[i] = a[i]! ^ b[i]!;
  return out;
}

function constantTimeEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a[i]! ^ b[i]!;
  return diff === 0;
}

function saslName(name: string): string {
  return name.replace(/=/g, "=3D").replace(/,/g, "=2C");
}

export function randomNonce(): string {
  const bytes = new Uint8Array(18);
  globalThis.crypto.getRandomValues(bytes);
  return toBase64(bytes);
}

/** Shortest password the client accepts for a new credential. */
export const MIN_PASSWORD_LENGTH = 8;

/** What a server stores for a user instead of the password (RFC 5802). */
export interface ScramCredential {
  iterations: number;
  salt: Uint8Array;
  storedKey: Uint8Array;
  serverKey: Uint8Array;
}

/**
 * Derives the SCRAM-SHA-256 credential for a new password with a fresh
 * random salt, so the server never sees the password (decision 50). The
 * password is used as its UTF-8 bytes, as at login. Throws a RangeError
 * for passwords shorter than {@link MIN_PASSWORD_LENGTH} characters.
 */
export async function scramCredential(password: string, iterations = 4096): Promise<ScramCredential> {
  if ([...password].length < MIN_PASSWORD_LENGTH) {
    throw new RangeError(`a password needs at least ${MIN_PASSWORD_LENGTH} characters`);
  }
  const salt = new Uint8Array(16);
  globalThis.crypto.getRandomValues(salt);
  return deriveCredential(password, salt, iterations);
}

/** Derives a credential from a password and a given salt. */
export async function deriveCredential(
  password: string,
  salt: Uint8Array,
  iterations: number,
): Promise<ScramCredential> {
  const salted = await saltedPassword(password, salt, iterations);
  return {
    iterations,
    salt,
    storedKey: await sha256(await hmac(salted, encoder.encode("Client Key"))),
    serverKey: await hmac(salted, encoder.encode("Server Key")),
  };
}

export class ScramError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ScramError";
  }
}

/** One SCRAM exchange. */
export class ScramClient {
  readonly mechanism: string;
  private readonly gs2Header: string;
  private readonly channelBinding: Uint8Array | undefined;
  private readonly clientFirstBare: string;
  private expectedServerSignature?: Uint8Array;

  /**
   * @param channelBinding the 32-byte `tls-exporter` value of the TLS
   *   session, or `undefined` when there is none (plain SCRAM-SHA-256).
   * @param offered whether the server offers SCRAM-SHA-256-PLUS. If it does
   *   not and there is a value, the client says so, and a server that did
   *   offer it then knows that somebody in between took it off the list.
   */
  constructor(
    user: string,
    private readonly password: string,
    channelBinding: Uint8Array | undefined,
    private readonly clientNonce: string = randomNonce(),
    offered = true,
  ) {
    this.channelBinding = offered ? channelBinding : undefined;
    this.mechanism = this.channelBinding ? SCRAM_SHA_256_PLUS : SCRAM_SHA_256;
    this.gs2Header = this.channelBinding ? "p=tls-exporter,," : channelBinding ? "y,," : "n,,";
    this.clientFirstBare = `n=${saslName(user)},r=${clientNonce}`;
  }

  /** The client-first message. */
  clientFirst(): Uint8Array {
    return encoder.encode(this.gs2Header + this.clientFirstBare);
  }

  /** Answers server-first with client-final. */
  async clientFinal(serverFirst: Uint8Array): Promise<Uint8Array> {
    const text = decoder.decode(serverFirst);
    const attrs = new Map<string, string>();
    for (const part of text.split(",")) {
      const eq = part.indexOf("=");
      if (eq > 0) attrs.set(part.slice(0, eq), part.slice(eq + 1));
    }
    const nonce = attrs.get("r");
    const salt = attrs.get("s");
    const iterations = Number(attrs.get("i"));
    if (!nonce || !nonce.startsWith(this.clientNonce) || nonce.length === this.clientNonce.length) {
      throw new ScramError("server nonce does not extend the client nonce");
    }
    if (salt === undefined || !Number.isInteger(iterations) || iterations < 4096 || iterations > 10_000_000) {
      throw new ScramError("malformed server-first message");
    }
    const header = encoder.encode(this.gs2Header);
    const binding = new Uint8Array(header.length + (this.channelBinding?.length ?? 0));
    binding.set(header);
    if (this.channelBinding) binding.set(this.channelBinding, header.length);
    const withoutProof = `c=${toBase64(binding)},r=${nonce}`;
    const authMessage = encoder.encode(`${this.clientFirstBare},${text},${withoutProof}`);

    const salted = await saltedPassword(this.password, fromBase64(salt), iterations);
    const clientKey = await hmac(salted, encoder.encode("Client Key"));
    const storedKey = await sha256(clientKey);
    const clientSignature = await hmac(storedKey, authMessage);
    const proof = xor(clientKey, clientSignature);
    const serverKey = await hmac(salted, encoder.encode("Server Key"));
    this.expectedServerSignature = await hmac(serverKey, authMessage);
    return encoder.encode(`${withoutProof},p=${toBase64(proof)}`);
  }

  /** Verifies server-final. Throws unless the server proved it knows the credential. */
  verifyServerFinal(serverFinal: Uint8Array): void {
    const text = decoder.decode(serverFinal);
    if (text.startsWith("e=")) throw new ScramError(`server error: ${text.slice(2)}`);
    if (!text.startsWith("v=") || !this.expectedServerSignature) {
      throw new ScramError("malformed server-final message");
    }
    if (!constantTimeEqual(fromBase64(text.slice(2)), this.expectedServerSignature)) {
      throw new ScramError("server signature did not verify");
    }
  }
}
