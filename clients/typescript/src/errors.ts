/** Errors reported by the server, with W3C or Urdr error codes. */

export const W3C_ERRORS = "http://www.w3.org/2005/xqt-errors";
export const URDR_ERRORS = "urn:urdr:errors";

/** Where in the query an error was raised. Lines and columns start at 1. */
export interface SourceSpan {
  moduleUri: string;
  startLine: number;
  startColumn: number;
  endLine: number;
  endColumn: number;
}

/**
 * An error the server reported. `code` is the prefixed code, for example
 * `err:XPST0003` or `urdr:RES0001`.
 */
export class UrdrError extends Error {
  readonly code: string;
  constructor(
    readonly namespaceUri: string,
    readonly prefix: string,
    readonly localName: string,
    message: string,
    readonly span: SourceSpan | undefined,
    /** True if the server closed the connection after this error. */
    readonly fatal: boolean,
  ) {
    super(`${prefix}:${localName}: ${message}`);
    this.name = "UrdrError";
    this.code = `${prefix}:${localName}`;
  }

  /**
   * True for `urdr:RES0004`: a store or delete given an expected version
   * found the document changed, deleted or created since that version was
   * read, and did nothing (decision `conditional-store`).
   */
  get isVersionConflict(): boolean {
    return this.code === "urdr:RES0004";
  }

  /**
   * True for `urdr:TXN0001`: another transaction changed the same document
   * first. Nothing of this request was saved, and a transaction it was a
   * step of was rolled back; running it again is safe.
   */
  get isWriteConflict(): boolean {
    return this.code === "urdr:TXN0001";
  }

  /**
   * True for `urdr:LIMT0005`: the queries running on the server held all
   * the memory it lets queries hold together, so the request was stopped
   * (decision `query-memory-budget`). Nothing was changed, and sending it
   * again once fewer queries run may succeed. Unlike `urdr:LIMT0001`, it
   * says nothing about the request's own size.
   */
  get isServerBusy(): boolean {
    return this.code === "urdr:LIMT0005";
  }
}

/** The connection is closed or failed; pending requests end with this. */
export class ConnectionClosedError extends Error {
  constructor(message = "connection closed") {
    super(message);
    this.name = "ConnectionClosedError";
  }
}

/**
 * Connecting and logging in took longer than the connect time limit
 * (`connectTimeoutMs`, 30 s by default): the server accepted the
 * connection but did not answer, or the network dropped it silently.
 */
export class ConnectTimeoutError extends Error {
  constructor(
    readonly where: string,
    readonly limitMs: number,
  ) {
    super(`no answer from ${where} within ${limitMs % 1000 === 0 ? `${limitMs / 1000} s` : `${limitMs} ms`}`);
    this.name = "ConnectTimeoutError";
  }
}
