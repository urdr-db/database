/**
 * What copying a backup needs on either side (decision `backup-transfer`):
 * which paths a backup may hold, and how its files are cut into pieces.
 */

/** The largest piece asked for or sent in one request: 1 MiB. */
export const BACKUP_PIECE = 1 << 20;

/** How many pieces are in flight at once. */
export const BACKUP_PIECES_IN_FLIGHT = 8;

/**
 * The parts of `path`, a file of a backup, or `undefined` when it is none:
 * `backup.json`, or a path under `database/` of plain parts, so that it stays
 * inside a folder on every system, whatever a server sends.
 */
export function backupFileParts(path: string): string[] | undefined {
  const parts = path.split("/");
  const top = parts.length === 1 ? parts[0] === "backup.json" : parts[0] === "database";
  const plain = (p: string) =>
    p !== "" && p !== "." && p !== ".." && !/[\\:*?"<>|\u0000-\u001f\u007f]/.test(p);
  return top && parts.every(plain) ? parts : undefined;
}

/**
 * The pieces of a file of `size` bytes, as offsets and lengths of at most
 * `piece` bytes; one empty piece for an empty file, so that it is written too.
 */
export function backupPieces(size: number, piece = BACKUP_PIECE): [number, number][] {
  const out: [number, number][] = [];
  for (let offset = 0; offset < size; offset += piece) out.push([offset, Math.min(piece, size - offset)]);
  return out.length > 0 ? out : [[0, 0]];
}
