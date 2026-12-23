// @vitest-environment node
import { crc32, deflateRawSync } from 'node:zlib';
import { describe, expect, it } from 'vitest';
import { readMailFiles, StreamedParts } from '../src/lib/mailFiles.ts';
import { zipEntries } from '../src/lib/zip.ts';

const number = (size, value) => {
  const bytes = Buffer.alloc(size);
  if (size === 8) bytes.writeBigUInt64LE(BigInt(value));
  else if (size === 4) bytes.writeUInt32LE(value);
  else bytes.writeUInt16LE(value);
  return bytes;
};
const short = (value) => number(2, value);
const long = (value) => number(4, value);
const huge = (value) => number(8, value);

function zip(files, { isLarge = false, flags = 0x800, method = 8 } = {}) {
  const parts = [];
  const directory = [];
  let offset = 0;
  for (const [path, text] of Object.entries(files)) {
    const [name, content] = [Buffer.from(path), Buffer.from(text)];
    const packed = method === 8 ? deflateRawSync(content) : content;
    const sizes = [long(crc32(content)), long(packed.length), long(content.length)];
    const start = [short(20), short(flags), short(method), long(0)];
    const local = [long(0x04034b50), ...start, ...sizes, short(name.length), short(0), name, packed];
    const extra = isLarge ? [short(1), short(24), huge(content.length), huge(packed.length), huge(offset)] : [];
    const listedSizes = isLarge ? [long(crc32(content)), long(0xffffffff), long(0xffffffff)] : sizes;
    const rest = [short(name.length), short(isLarge ? 28 : 0), short(0), short(0), short(0), long(0)];
    const place = long(isLarge ? 0xffffffff : offset);
    directory.push(long(0x02014b50), short(20), ...start, ...listedSizes, ...rest, place, name, ...extra);
    parts.push(...local);
    offset += Buffer.concat(local).length;
  }
  const listed = Buffer.concat(directory);
  const count = Object.keys(files).length;
  if (isLarge) {
    const record = [long(0x06064b50), huge(44), short(45), short(45), long(0), long(0), huge(count), huge(count)];
    const locator = [long(0x07064b50), long(0), huge(offset + listed.length), long(1)];
    const end = [long(0x06054b50), short(0), short(0), short(0xffff), short(0xffff), long(0xffffffff), long(0xffffffff), short(0)];
    return new File([Buffer.concat([...parts, listed, ...record, huge(listed.length), huge(offset), ...locator, ...end])], 'mail.zip');
  }
  const end = [long(0x06054b50), short(0), short(0), short(count), short(count), long(listed.length), long(offset), short(4)];
  return new File([Buffer.concat([...parts, listed, ...end, Buffer.from('note')])], 'mail.zip');
}

const readAll = async (entry) => new Response(await entry.open()).text();
const MBOX = 'From lan@example.com Mon Dec  1 08:00:00 2026\nSubject: Hi\n\nHello\n'.repeat(400);

describe('a zip archive', () => {
  it.each([{}, { method: 0 }, { isLarge: true }])('opens with %o', async (form) => {
    const entries = await zipEntries(zip({ 'Takeout/Thư/Đơn hàng.mbox': MBOX, 'readme.html': '<p>' }, form));
    expect(entries.map(({ path, size }) => [path, size])).toEqual([
      ['Takeout/Thư/Đơn hàng.mbox', MBOX.length],
      ['readme.html', 3],
    ]);
    expect(await readAll(entries[0])).toBe(MBOX);
  });

  it('with a password says so', async () => {
    const [entry] = await zipEntries(zip({ 'a.mbox': MBOX }, { flags: 0x801 }));
    await expect(entry.open()).rejects.toThrow('password');
  });

  it('that is no archive is refused', async () => {
    await expect(zipEntries(new File(['x'.repeat(100)], 'a.zip'))).rejects.toThrow('no directory');
  });
});

describe('files with mail', () => {
  it('are taken out of an archive, with the folder of single messages', async () => {
    const archive = zip({ 'Takeout/Mail/All mail.mbox': MBOX, 'Work/one.eml': 'Subject: Hi\n\nx', 'Takeout/index.html': 'x', 'empty.eml': '' });
    const { files, refused } = await readMailFiles([archive]);
    expect(files.map(({ name, folder }) => [name, folder])).toEqual([
      ['All mail.mbox', undefined],
      ['one.eml', 'Work'],
    ]);
    expect(refused).toEqual([]);
    expect(await (await files[0].part(100, 50)).text()).toBe(MBOX.slice(100, 150));
  });

  it('that cannot be used are named with the reason', async () => {
    const chosen = [
      new File(['x'], 'photo.jpg'),
      new File([''], 'nothing.mbox'),
      new File(['x'.repeat(50)], 'broken.zip'),
      zip({ 'photo.jpg': 'x' }),
    ];
    const { files, refused } = await readMailFiles(chosen);
    expect(files).toEqual([]);
    expect(refused).toEqual([
      { name: 'photo.jpg', problem: 'not_mail' },
      { name: 'nothing.mbox', problem: 'empty' },
      { name: 'broken.zip', problem: 'damaged' },
      { name: 'mail.zip', problem: 'empty' },
    ]);
  });
});

it('reads a packed file on from where the server wants it, and opens it again only to go back', async () => {
  let openings = 0;
  const parts = new StreamedParts(async () => {
    openings += 1;
    return ReadableStream.from(MBOX.match(/[^]{1,100}/g).map((part) => new TextEncoder().encode(part)));
  });
  const read = async (offset, length) => (await parts.part(offset, length)).text();
  expect(await read(0, 1000)).toBe(MBOX.slice(0, 1000));
  expect(await read(940, 1000)).toBe(MBOX.slice(940, 1940));
  expect(await read(MBOX.length - 10, 500)).toBe(MBOX.slice(-10));
  expect(openings).toBe(1);
  expect(await read(0, 10)).toBe(MBOX.slice(0, 10));
  expect(openings).toBe(2);
});
