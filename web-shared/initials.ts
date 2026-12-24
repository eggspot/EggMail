export interface Named {
  name?: string | null;
  address: string;
}

const TINTS = 6;

export function nameOf(person: Named): string {
  return person.name?.trim() || person.address;
}

export function tintOf(address: string): number {
  let sum = 0;
  for (const character of address.toLowerCase()) sum = (sum * 31 + (character.codePointAt(0) ?? 0)) >>> 0;
  return (sum % TINTS) + 1;
}

export function initialsOf(person: Named): string {
  const name = nameOf(person).split('@')[0] ?? '';
  const parts = name.split(/[\s._\-+]+/).filter((word) => /[\p{L}\p{N}]/u.test(word));
  const startingWithLetter = parts.filter((word) => /^\P{N}*\p{L}/u.test(word));
  const words = startingWithLetter.length ? startingWithLetter : parts;
  const letterOf = (word: string | undefined) => word?.match(/[\p{L}\p{N}]\p{M}*/u)?.[0] ?? '';
  const first = letterOf(words[0]);
  const last = words.length > 1 ? letterOf(words.at(-1)) : (words[0]?.slice(first.length).match(/\p{L}\p{M}*/u)?.[0] ?? '');
  return (first + last).toLocaleUpperCase() || '?';
}
