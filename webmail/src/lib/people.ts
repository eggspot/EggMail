import type { Contact, Mailbox } from '../api/types';

export { initialsOf, nameOf, tintOf } from '../../../web-shared/initials';

const COMPLETE_ADDRESS = /^[^\s@<>()",;:\\[\]]+@[^\s@<>()",;:\\[\]]+\.[^\s@<>()",;:\\[\].]{2,}$/u;
const NAMED_ADDRESS = /^\s*(?:"((?:[^"\\]|\\.)*)"|([^<>"]*?))\s*<\s*([^<>\s]+)\s*>\s*$/;
const NEEDS_QUOTES = /[^\p{L}\p{N}\p{M} !#$%&'*+\-/=?^_`{|}~]/u;

export interface Recipient extends Contact {
  isValid: boolean;
}

export function domainOf(address: string): string {
  return address.slice(address.lastIndexOf('@') + 1).toLowerCase();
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
