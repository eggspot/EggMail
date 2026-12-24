import { derived, effect, untracked, useLocation } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { mailPath, SEARCH } from '../lib/places';
import { NO_SEARCH, readSearch, writeSearch } from '../lib/searchChoice';
import type { SearchChoice } from '../lib/searchChoice';
import type { Row } from '../state/rows';

export interface MailPlace {
  mailboxId: string;
  view: string;
  threadId: string | null;
}

export interface MailNavigation {
  choice: Live<SearchChoice>;
  search: Live<string>;
  go: (view: string, threadId: string | null, isReplacing?: boolean) => void;
  openRow: (row: Row) => void;
  startSearch: (words: string) => void;
  changeSearch: (change: Partial<SearchChoice>) => void;
  leaveSearch: () => void;
}

interface Shown {
  list: string;
  threadId: string | null;
}

export function useMailNavigation(place: Live<MailPlace>): MailNavigation {
  const { url, query, route, back } = useLocation();
  const isSearch = derived(() => place().view === SEARCH);
  const choice = derived(() => (isSearch() ? readSearch(query()) : NO_SEARCH));
  const search = derived(() => (isSearch() ? writeSearch(choice()) : ''));
  const list = () => (isSearch() ? `${SEARCH}?${search()}` : `${place().mailboxId}/${place().view}`);

  let shown: Shown | null = null;
  let isListBehind = false;
  let isReplacingThread = false;
  let beforeSearch: string | null = null;

  const arrive = (address: string) => {
    const before = shown;
    const { threadId } = place();
    shown = { list: list(), threadId };
    if (!isSearch()) beforeSearch = address;
    if (!threadId) isListBehind = false;
    else if (!isReplacingThread) isListBehind = before?.list === shown.list && !before.threadId;
    isReplacingThread = false;
  };
  effect(() => {
    const address = url();
    untracked(() => arrive(address));
  });

  const showThread = (path: string) => {
    const isAnother = place().threadId !== null;
    isReplacingThread = isAnother;
    route(path, isAnother);
  };
  const showSearch = (wanted: SearchChoice, isReplacing: boolean) =>
    route(mailPath(place().mailboxId, SEARCH, null, writeSearch(wanted)), isReplacing);

  return {
    choice,
    search,
    go: (wantedView, wantedThread, isReplacing = false) => {
      const { mailboxId, view, threadId } = place();
      const isSameView = wantedView === view;
      if (isSameView && threadId && !wantedThread && isListBehind) return back();
      const path = mailPath(mailboxId, wantedView, wantedThread, isSameView ? search() : '');
      if (wantedThread && isSameView) return showThread(path);
      route(path, isReplacing || (isSameView && threadId !== null));
    },
    openRow: (row) => showThread(mailPath(row.mailboxId, place().view, row.threadId, search())),
    startSearch: (words) => showSearch({ ...choice(), words }, isSearch()),
    changeSearch: (change) => showSearch({ ...choice(), ...change }, true),
    leaveSearch: () => route(beforeSearch ?? mailPath(place().mailboxId), true),
  };
}
