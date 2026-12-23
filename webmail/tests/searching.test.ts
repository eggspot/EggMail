import { describe, expect, it } from 'vitest';
import { matchedParts, searchedWords } from '../src/lib/matches';
import { isEmptySearch, NO_SEARCH, readSearch, searchIn, writeSearch } from '../src/lib/searchChoice';
import type { SearchChoice } from '../src/lib/searchChoice';
import { folder } from './samples';

const marked = (text: string, query: string) =>
  matchedParts(text, searchedWords(query))
    .map((part) => (part.isMatch ? `[${part.text}]` : part.text))
    .join('');

describe('marking what was found', () => {
  it('ignores accents and case, as the server does', () => {
    expect(marked('Báo giá men gốm đợt tháng 12', 'bao GOM dot')).toBe('[Báo] giá men [gốm] [đợt] tháng 12');
  });

  it('marks the beginnings of words only', () => {
    expect(marked('Kiln and kilns, limekiln', 'kiln')).toBe('[Kiln] and [kiln]s, limekiln');
  });

  it('marks nothing for conditions', () => {
    expect(marked('from lan', 'from:lan has:attachment')).toBe('from lan');
  });

  it('marks letters written with separate accents whole', () => {
    expect(marked('gốm'.normalize('NFD'), 'go')).toBe(`[${'gố'.normalize('NFD')}]m`);
  });
});

describe('a search in the address of the page', () => {
  const choice: SearchChoice = {
    words: 'men gốm',
    from: 'minh',
    folder: 'archive',
    hasFiles: true,
    isUnread: true,
    days: 30,
    isEverywhere: true,
    isOneMailbox: true,
  };

  it('can be written and read again', () => {
    expect(readSearch(Object.fromEntries(new URLSearchParams(writeSearch(choice))))).toEqual(choice);
    expect(writeSearch(NO_SEARCH)).toBe('');
  });

  it('ignores a number of days that is not offered', () => {
    expect(readSearch({ q: 'x', days: '12' }).days).toBeNull();
  });

  it('becomes the question to the server', () => {
    const folders = [folder({ role: 'archive', id: 'f9' })];
    const asked = searchIn(folders, choice, new Date(2026, 11, 23, 15, 0));
    expect(asked).toEqual({
      q: 'men gốm',
      from: 'minh',
      folderId: 'f9',
      attachment: true,
      seen: false,
      after: new Date(2026, 10, 23).toISOString(),
      includeDiscarded: true,
    });
  });

  it('asks nothing in a mailbox without the folder', () => {
    expect(searchIn([folder()], choice, new Date())).toBeNull();
  });

  it('is empty without words and filters', () => {
    expect(isEmptySearch({ ...NO_SEARCH, words: '  ', isEverywhere: true })).toBe(true);
    expect(isEmptySearch({ ...NO_SEARCH, isUnread: true })).toBe(false);
  });
});
