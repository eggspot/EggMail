import type { Contact, Mailbox } from '../api/types';

const TINTS = 6;
const COMPLETE_ADDRESS = /^[^\s@<>()",;:\\[\]]+@[^\s@<>()",;:\\[\]]+\.[^\s@<>()",;:\\[\].]{2,}$/u;
const NAMED_ADDRESS = /^\s*(?:"((?:[^"\\]|\\.)*)"|([^<>"]*?))\s*<\s*([^<>\s]+)\s*>\s*$/;
const NEEDS_QUOTES = /[^\p{L}\p{N}\p{M} !#$%&'*+\-/=?^_`{|}~]/u;

export interface Recipient extends Contact {
  isValid: boolean;
}

export function nameOf(person: Contact): string {
  return person.name?.trim() || person.address;
}

export function domainOf(address: string): string {
  return address.slice(address.lastIndexOf('@') + 1).toLowerCase();
}

export function tintOf(address: string): number {
  let sum = 0;
  for (const character of address.toLowerCase()) sum = (sum * 31 + (character.codePointAt(0) ?? 0)) >>> 0;
  return (sum % TINTS) + 1;
}

export function initialsOf(person: Contact): string {
  const name = nameOf(person).split('@')[0] ?? '';
  const parts = name.split(/[\s._\-+]+/).filter((word) => /[\p{L}\p{N}]/u.test(word));
  const startingWithLetter = parts.filter((word) => /^\P{N}*\p{L}/u.test(word));
  const words = startingWithLetter.length ? startingWithLetter : parts;
  const letterOf = (word: string | undefined) => word?.match(/[\p{L}\p{N}]\p{M}*/u)?.[0] ?? '';
  const first = letterOf(words[0]);
  const last = words.length > 1 ? letterOf(words.at(-1)) : (words[0]?.slice(first.length).match(/\p{L}\p{M}*/u)?.[0] ?? '');
  return (first + last).toLocaleUpperCase() || '?';
}

export function isComplete(address: string): boolean {
  return COMPLETE_ADDRESS.test(address);
}

export function recipientOf(text: string): Recipient | null {
  const typed = text.trim();
  if (!typed) return null;
  const named = NAMED_ADDRESS.exec(typed);
  const address = named?.[3] ?? typed;
  const name = (named?.[1]?.replace(/\\(.)/g, '$1') ?? named?.[2])?.trim();
  return { ...(name ? { name } : {}), address, isValid: isComplete(address) };
}

export function recipientsOf(text: string): Recipient[] {
  const parts: string[] = [];
  let part = '';
  let isQuoted = false;
  let isInAngles = false;
  for (const character of text) {
    if (character === '"') isQuoted = !isQuoted;
    else if (character === '<') isInAngles = true;
    else if (character === '>') isInAngles = false;
    if (!isQuoted && !isInAngles && /[,;\r\n]/.test(character)) {
      parts.push(part);
      part = '';
    } else {
      part += character;
    }
  }
  parts.push(part);
  return parts.map(recipientOf).filter((recipient) => recipient !== null);
}

export function written(person: Contact): string {
  const name = person.name?.trim();
  if (!name) return person.address;
  const safe = NEEDS_QUOTES.test(name) ? `"${name.replace(/["\\]/g, '\\$&')}"` : name;
  return `${safe} <${person.address}>`;
}

export function hasAddress(mailbox: Mailbox, address: string): boolean {
  const wanted = address.toLowerCase();
  return mailbox.address.toLowerCase() === wanted || mailbox.aliases.some((alias) => alias.toLowerCase() === wanted);
}

export function without(people: Contact[], isLeftOut: (person: Contact) => boolean): Contact[] {
  const known = new Set<string>();
  return people.filter((person) => {
    const address = person.address.toLowerCase();
    if (known.has(address) || isLeftOut(person)) return false;
    known.add(address);
    return true;
  });
}
