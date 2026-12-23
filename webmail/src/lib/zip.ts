const END_OF_DIRECTORY = 0x06054b50;
const END_OF_DIRECTORY_64 = 0x06064b50;
const LOCATOR_64 = 0x07064b50;
const DIRECTORY_ENTRY = 0x02014b50;
const LOCAL_ENTRY = 0x04034b50;
const END_SIZE = 22;
const LOCATOR_SIZE = 20;
const LONGEST_COMMENT = 0xffff;
const SMALL_LIMIT = 0xffffffff;
const COUNT_LIMIT = 0xffff;
const STORED = 0;
const DEFLATED = 8;
const LARGEST_DIRECTORY = 256 * 1024 * 1024;

export class ZipError extends Error {
  override name = 'ZipError';
}

export interface ZipEntry {
  path: string;
  size: number;
  open: () => Promise<ReadableStream<Uint8Array>>;
}

interface Directory {
  offset: number;
  size: number;
  count: number;
}

async function viewOf(file: Blob, start: number, end: number): Promise<DataView> {
  return new DataView(await file.slice(start, end).arrayBuffer());
}

function largeNumber(view: DataView, offset: number): number {
  const value = Number(view.getBigUint64(offset, true));
  if (!Number.isSafeInteger(value)) throw new ZipError('A size in the archive is too large.');
  return value;
}

async function findDirectory(file: Blob): Promise<Directory> {
  const tailStart = Math.max(0, file.size - END_SIZE - LONGEST_COMMENT);
  const tail = await viewOf(file, tailStart, file.size);
  let end = tail.byteLength - END_SIZE;
  while (end >= 0 && tail.getUint32(end, true) !== END_OF_DIRECTORY) end -= 1;
  if (end < 0) throw new ZipError('The archive has no directory.');
  const directory = {
    count: tail.getUint16(end + 10, true),
    size: tail.getUint32(end + 12, true),
    offset: tail.getUint32(end + 16, true),
  };
  const isLarge = directory.count === COUNT_LIMIT || directory.size === SMALL_LIMIT || directory.offset === SMALL_LIMIT;
  return isLarge ? findLargeDirectory(file, tailStart + end) : directory;
}

async function findLargeDirectory(file: Blob, end: number): Promise<Directory> {
  const locator = await viewOf(file, Math.max(0, end - LOCATOR_SIZE), end);
  if (locator.byteLength < LOCATOR_SIZE || locator.getUint32(0, true) !== LOCATOR_64) {
    throw new ZipError('The directory of the large archive is missing.');
  }
  const start = largeNumber(locator, 8);
  const record = await viewOf(file, start, start + 56);
  if (record.byteLength < 56 || record.getUint32(0, true) !== END_OF_DIRECTORY_64) {
    throw new ZipError('The directory of the large archive is damaged.');
  }
  return { count: largeNumber(record, 32), size: largeNumber(record, 40), offset: largeNumber(record, 48) };
}

interface LargeFields {
  size: number;
  packedSize: number;
  offset: number;
}

function withLargeFields(extra: DataView, small: LargeFields): LargeFields {
  let position = 0;
  while (position + 4 <= extra.byteLength) {
    const id = extra.getUint16(position, true);
    const length = extra.getUint16(position + 2, true);
    if (id !== 1) {
      position += 4 + length;
      continue;
    }
    const fields = { ...small };
    let field = position + 4;
    for (const name of ['size', 'packedSize', 'offset'] as const) {
      if (small[name] !== SMALL_LIMIT) continue;
      fields[name] = largeNumber(extra, field);
      field += 8;
    }
    return fields;
  }
  return small;
}

export async function zipEntries(file: Blob): Promise<ZipEntry[]> {
  const directory = await findDirectory(file);
  if (directory.size > LARGEST_DIRECTORY) throw new ZipError('The archive holds too many files.');
  const view = await viewOf(file, directory.offset, directory.offset + directory.size);
  const utf8 = new TextDecoder();
  const entries: ZipEntry[] = [];
  let position = 0;
  for (let index = 0; index < directory.count; index += 1) {
    if (position + 46 > view.byteLength || view.getUint32(position, true) !== DIRECTORY_ENTRY) {
      throw new ZipError('The directory of the archive is damaged.');
    }
    const isEncrypted = (view.getUint16(position + 8, true) & 1) === 1;
    const method = view.getUint16(position + 10, true);
    const nameLength = view.getUint16(position + 28, true);
    const extraLength = view.getUint16(position + 30, true);
    const commentLength = view.getUint16(position + 32, true);
    const nameStart = position + 46;
    const path = utf8.decode(new Uint8Array(view.buffer, view.byteOffset + nameStart, nameLength));
    const extra = new DataView(view.buffer, view.byteOffset + nameStart + nameLength, extraLength);
    const fields = withLargeFields(extra, {
      packedSize: view.getUint32(position + 20, true),
      size: view.getUint32(position + 24, true),
      offset: view.getUint32(position + 42, true),
    });
    position = nameStart + nameLength + extraLength + commentLength;
    if (path.endsWith('/')) continue;
    entries.push({ path, size: fields.size, open: () => openEntry(file, fields, method, isEncrypted) });
  }
  return entries;
}

async function openEntry(
  file: Blob,
  { offset, packedSize }: LargeFields,
  method: number,
  isEncrypted: boolean,
): Promise<ReadableStream<Uint8Array>> {
  if (isEncrypted) throw new ZipError('The archive has a password.');
  const head = await viewOf(file, offset, offset + 30);
  if (head.byteLength < 30 || head.getUint32(0, true) !== LOCAL_ENTRY) throw new ZipError('A file in the archive is damaged.');
  const start = offset + 30 + head.getUint16(26, true) + head.getUint16(28, true);
  const packed = file.slice(start, start + packedSize).stream();
  if (method === STORED) return packed;
  if (method !== DEFLATED) throw new ZipError('The archive uses a compression that browsers cannot open.');
  return packed.pipeThrough(new DecompressionStream('deflate-raw') as ReadableWritablePair<Uint8Array, Uint8Array<ArrayBuffer>>);
}
