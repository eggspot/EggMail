import { api } from '../api/endpoints';
import type { Mailbox } from '../api/types';

const PAGES = 20;

export async function everyMailbox(): Promise<Mailbox[]> {
  const found: Mailbox[] = [];
  let cursor: string | undefined;
  for (let page = 0; page < PAGES; page += 1) {
    const { items, next_cursor: next } = await api.mailboxes({ cursor, limit: 200 });
    found.push(...items);
    if (!next) break;
    cursor = next;
  }
  return found;
}
