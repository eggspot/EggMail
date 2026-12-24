import type { Folder, SearchQuery } from '../api/types';
import { folderNamed } from './shapes';

export interface SearchChoice {
  words: string;
  from: string;
  folder: string;
  hasFiles: boolean;
  isUnread: boolean;
  days: number | null;
  isEverywhere: boolean;
  isOneMailbox: boolean;
}

export const DAY_CHOICES = [7, 30, 365];

export const NO_SEARCH: SearchChoice = {
  words: '',
  from: '',
  folder: '',
  hasFiles: false,
  isUnread: false,
  days: null,
  isEverywhere: false,
  isOneMailbox: false,
};

export function readSearch(query: Record<string, string>): SearchChoice {
  const days = Number(query.days);
  return {
    words: query.q ?? '',
    from: query.from ?? '',
    folder: query.in ?? '',
    hasFiles: query.files === '1',
    isUnread: query.unread === '1',
    days: DAY_CHOICES.includes(days) ? days : null,
    isEverywhere: query.deep === '1',
    isOneMailbox: query.box === 'this',
  };
}

export function writeSearch(choice: SearchChoice): string {
  const query = new URLSearchParams();
  if (choice.words) query.set('q', choice.words);
  if (choice.from) query.set('from', choice.from);
  if (choice.folder) query.set('in', choice.folder);
  if (choice.hasFiles) query.set('files', '1');
  if (choice.isUnread) query.set('unread', '1');
  if (choice.days) query.set('days', String(choice.days));
  if (choice.isEverywhere) query.set('deep', '1');
  if (choice.isOneMailbox) query.set('box', 'this');
  return query.toString();
}

export function isEmptySearch(choice: SearchChoice): boolean {
  const { words, from, folder, hasFiles, isUnread, days } = choice;
  return !words.trim() && !from && !folder && !hasFiles && !isUnread && !days;
}

export function searchIn(folders: Folder[] | undefined, choice: SearchChoice, now: Date): SearchQuery | null {
  const folder = choice.folder ? folderNamed(folders ?? [], choice.folder) : undefined;
  if (choice.folder && !folder) return null;
  const since = choice.days ? new Date(now.getFullYear(), now.getMonth(), now.getDate() - choice.days) : null;
  return {
    ...(choice.words.trim() ? { q: choice.words.trim() } : {}),
    ...(choice.from ? { from: choice.from } : {}),
    ...(folder ? { folderId: folder.id } : {}),
    ...(choice.hasFiles ? { attachment: true } : {}),
    ...(choice.isUnread ? { seen: false } : {}),
    ...(since ? { after: since.toISOString() } : {}),
    ...(choice.isEverywhere ? { includeDiscarded: true } : {}),
  };
}
