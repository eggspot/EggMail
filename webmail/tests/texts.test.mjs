// @vitest-environment node
import { readdirSync, readFileSync } from 'node:fs';
import { join, sep } from 'node:path';
import { describe, expect, it } from 'vitest';
import { en } from '../src/i18n/en.ts';
import { vi as vietnamese } from '../src/i18n/vi.ts';

const SOURCE = join(import.meta.dirname, '..', 'src');
const isGroup = (value) => value !== null && typeof value === 'object' && !Array.isArray(value) && !(value instanceof RegExp);

function leaves(texts, path = '') {
  return Object.entries(texts).flatMap(([name, value]) =>
    isGroup(value) ? leaves(value, `${path}${name}.`) : [[`${path}${name}`, value]],
  );
}

const code = readdirSync(SOURCE, { recursive: true })
  .filter((name) => /\.tsx?$/.test(name) && !name.startsWith(`i18n${sep}en`) && !name.startsWith(`i18n${sep}vi`))
  .map((name) => readFileSync(join(SOURCE, name), 'utf8'))
  .join('\n');

const CHOSEN_BY_THE_SERVER = [
  'problems.', 'reasons.', 'signIn.problems.', 'ai.did.', 'ai.consent.problems.', 'reader.delivery.', 'reader.recipientStates.',
  'folderNames.', 'list.empty.', 'contacts.kinds.',
];

describe('the texts', () => {
  const english = new Map(leaves(en));
  const translated = new Map(leaves(vietnamese));

  it('exist in every language', () => {
    expect([...translated.keys()].sort()).toEqual([...english.keys()].sort());
  });

  it('are of the same kind in every language', () => {
    for (const [name, text] of english) expect([name, typeof translated.get(name)]).toEqual([name, typeof text]);
  });

  it('are never empty', () => {
    for (const [name, text] of [...english, ...translated]) if (typeof text === 'string') expect([name, text.trim()]).not.toEqual([name, '']);
  });

  it('are all used', () => {
    const isUsed = (name) => new RegExp(`\\b${name.split('.').at(-1)}\\b`).test(code);
    const unused = [...english.keys()].filter((name) => !CHOSEN_BY_THE_SERVER.some((start) => name.startsWith(start)) && !isUsed(name));
    expect(unused).toEqual([]);
  });
});
