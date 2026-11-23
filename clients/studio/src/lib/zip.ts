// Zip archives, written and read in the browser with no library
// (work package ST-13 part 3, decision `studio-projects`). Entries are
// compressed with the browser's own deflate (CompressionStream), or kept
// as they are. Only what a project needs is supported: no encryption, no
// ZIP64, no archives split over several files.

/** One file or folder in an archive. A folder's path ends in `/`. */
export interface ZipEntry {
  path: string;
  data: Uint8Array;
  /** Last change, in milliseconds since the epoch. */
  modified: number;
}

/** How much an archive being read may unpack to, so a small archive
 * cannot fill the browser's memory. */
export interface ZipLimits {
  entries: number;
  /** Bytes unpacked, in all. */
  total: number;
  /** Bytes unpacked, in one entry. */
  entry: number;
}

export const DEFAULT_LIMITS: ZipLimits = { entries: 5000, total: 64 << 20, entry: 16 << 20 };

/** Why an archive could not be read. */
export class ZipError extends Error {}

const LOCAL = 0x04034b50;
const CENTRAL = 0x02014b50;
const END = 0x06054b50;
/** Bit 11 of the flags: names and comments are UTF-8. */
const UTF8 = 0x0800;

let table: Uint32Array | undefined;

/** The CRC-32 every zip entry carries (ISO 3309). */
export function crc32(data: Uint8Array): number {
  if (!table) {
    table = new Uint32Array(256);
    for (let n = 0; n < 256; n++) {
      let c = n;
      for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
      table[n] = c >>> 0;
    }
  }
  let crc = 0xffffffff;
  for (const b of data) crc = table[(crc ^ b) & 0xff]! ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}

async function through(data: Uint8Array, stream: CompressionStream | DecompressionStream, limit = Infinity): Promise<Uint8Array> {
  const reader = new Blob([data as BlobPart]).stream().pipeThrough(stream).getReader();
  const parts: Uint8Array[] = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.length;
    if (size > limit) {
      await reader.cancel();
      throw new ZipError("An entry unpacks to more than its size says, or more than Studio takes.");
    }
    parts.push(value);
  }
  const out = new Uint8Array(size);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

/** Date and time in MS-DOS form, as zip keeps them: local time, two-second steps. */
function dosTime(ms: number): { time: number; date: number } {
  const d = new Date(ms);
  const year = Math.min(Math.max(d.getFullYear(), 1980), 2107);
  return {
    time: (d.getHours() << 11) | (d.getMinutes() << 5) | (d.getSeconds() >> 1),
    date: ((year - 1980) << 9) | ((d.getMonth() + 1) << 5) | d.getDate(),
  };
}

function fromDos(time: number, date: number): number {
  return new Date(1980 + (date >> 9), ((date >> 5) & 15) - 1, date & 31, time >> 11, (time >> 5) & 63, (time & 31) * 2).getTime();
}

/** Writes `entries` as a zip archive. */
export async function writeZip(entries: ZipEntry[]): Promise<Blob> {
  const utf8 = new TextEncoder();
  const parts: Uint8Array[] = [];
  const central: Uint8Array[] = [];
  let offset = 0;
  for (const e of entries) {
    const name = utf8.encode(e.path);
    const folder = e.path.endsWith("/");
    const deflated = folder || e.data.length === 0 ? e.data : await through(e.data, new CompressionStream("deflate-raw"));
    // Keep an entry as it is when deflate does not make it smaller.
    const method = !folder && deflated.length < e.data.length ? 8 : 0;
    const body = method === 8 ? deflated : e.data;
    const crc = crc32(e.data);
    const { time, date } = dosTime(e.modified);
    if (offset > 0xfffffff0 || body.length > 0xfffffff0) throw new ZipError("The archive would be too large.");

    const local = new DataView(new ArrayBuffer(30));
    local.setUint32(0, LOCAL, true);
    local.setUint16(4, 20, true);
    local.setUint16(6, UTF8, true);
    local.setUint16(8, method, true);
    local.setUint16(10, time, true);
    local.setUint16(12, date, true);
    local.setUint32(14, crc, true);
    local.setUint32(18, body.length, true);
    local.setUint32(22, e.data.length, true);
    local.setUint16(26, name.length, true);
    parts.push(new Uint8Array(local.buffer), name, body);

    const dir = new DataView(new ArrayBuffer(46));
    dir.setUint32(0, CENTRAL, true);
    dir.setUint16(4, 20, true);
    dir.setUint16(6, 20, true);
    dir.setUint16(8, UTF8, true);
    dir.setUint16(10, method, true);
    dir.setUint16(12, time, true);
    dir.setUint16(14, date, true);
    dir.setUint32(16, crc, true);
    dir.setUint32(20, body.length, true);
    dir.setUint32(24, e.data.length, true);
    dir.setUint16(28, name.length, true);
    // MS-DOS directory attribute for folders.
    dir.setUint32(38, folder ? 0x10 : 0, true);
    dir.setUint32(42, offset, true);
    central.push(new Uint8Array(dir.buffer), name);
    offset += 30 + name.length + body.length;
  }
  const size = central.reduce((n, p) => n + p.length, 0);
  if (entries.length > 0xffff) throw new ZipError("The archive would hold too many files.");
  const end = new DataView(new ArrayBuffer(22));
  end.setUint32(0, END, true);
  end.setUint16(8, entries.length, true);
  end.setUint16(10, entries.length, true);
  end.setUint32(12, size, true);
  end.setUint32(16, offset, true);
  return new Blob([...parts, ...central, new Uint8Array(end.buffer)] as BlobPart[], { type: "application/zip" });
}

/** Reads a zip archive's entries, checking each one's CRC-32. Folders come
 * back with paths ending in `/` and no data. */
export async function readZip(bytes: Uint8Array, limits: ZipLimits = DEFAULT_LIMITS): Promise<ZipEntry[]> {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  // The end record is in the last 22 bytes, or before a comment of up to 64 KiB.
  let end = -1;
  for (let at = bytes.length - 22; at >= Math.max(0, bytes.length - 22 - 0xffff); at--) {
    if (view.getUint32(at, true) === END) {
      end = at;
      break;
    }
  }
  if (end < 0) throw new ZipError("This is not a zip archive.");
  if (view.getUint16(end + 4, true) !== 0 || view.getUint16(end + 6, true) !== 0) throw new ZipError("Archives split over several files are not supported.");
  const count = view.getUint16(end + 10, true);
  const dirSize = view.getUint32(end + 12, true);
  let at = view.getUint32(end + 16, true);
  if (count === 0xffff || at === 0xffffffff || dirSize === 0xffffffff) throw new ZipError("ZIP64 archives are not supported.");
  if (count > limits.entries) throw new ZipError(`The archive holds more than ${limits.entries} entries.`);
  if (at + dirSize > end) throw new ZipError("The archive is damaged.");

  const decoder = new TextDecoder();
  const legacy = new TextDecoder("latin1");
  const out: ZipEntry[] = [];
  let total = 0;
  for (let i = 0; i < count; i++) {
    if (at + 46 > end || view.getUint32(at, true) !== CENTRAL) throw new ZipError("The archive is damaged.");
    const flags = view.getUint16(at + 8, true);
    const method = view.getUint16(at + 10, true);
    const time = view.getUint16(at + 12, true);
    const date = view.getUint16(at + 14, true);
    const crc = view.getUint32(at + 16, true);
    const packed = view.getUint32(at + 20, true);
    const size = view.getUint32(at + 24, true);
    const nameLength = view.getUint16(at + 28, true);
    const extraLength = view.getUint16(at + 30, true);
    const commentLength = view.getUint16(at + 32, true);
    const offset = view.getUint32(at + 42, true);
    const rawName = bytes.subarray(at + 46, at + 46 + nameLength);
    const path = (flags & UTF8 ? decoder : legacy).decode(rawName).replaceAll("\\", "/");
    at += 46 + nameLength + extraLength + commentLength;

    if (flags & 1) throw new ZipError(`${path} is encrypted.`);
    if (path.endsWith("/")) {
      out.push({ path, data: new Uint8Array(), modified: fromDos(time, date) });
      continue;
    }
    if (size > limits.entry) throw new ZipError(`${path} is larger than Studio takes (${limits.entry >> 20} MB).`);
    total += size;
    if (total > limits.total) throw new ZipError(`The archive unpacks to more than Studio takes (${limits.total >> 20} MB).`);
    if (offset + 30 > bytes.length || view.getUint32(offset, true) !== LOCAL) throw new ZipError("The archive is damaged.");
    const start = offset + 30 + view.getUint16(offset + 26, true) + view.getUint16(offset + 28, true);
    if (start + packed > bytes.length) throw new ZipError("The archive is damaged.");
    const body = bytes.subarray(start, start + packed);
    let data: Uint8Array;
    if (method === 0) data = body.slice();
    else if (method === 8) data = await through(body, new DecompressionStream("deflate-raw"), size).catch((e: unknown) => {
      throw e instanceof ZipError ? e : new ZipError(`${path} is damaged.`);
    });
    else throw new ZipError(`${path} is compressed in a way Studio does not read (method ${method}).`);
    if (data.length !== size || crc32(data) !== crc) throw new ZipError(`${path} is damaged.`);
    out.push({ path, data, modified: fromDos(time, date) });
  }
  return out;
}
