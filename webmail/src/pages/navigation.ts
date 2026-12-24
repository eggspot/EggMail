import { useLocation } from 'preact-iso';
import { useEffect, useRef } from 'preact/hooks';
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
  choice: SearchChoice;
  search: string;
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

export function useMailNavigation({ mailboxId, view, threadId }: MailPlace): MailNavigation {
  const { url, query, route, back } = useLocation();
  const isSearch = view === SEARCH;
  const choice = isSearch ? readSearch(query) : NO_SEARCH;
  const search = isSearch ? writeSearch(choice) : '';
  const list = isSearch ? `${SEARCH}?${search}` : `${mailboxId}/${view}`;

  const shown = useRef<Shown | null>(null);
  const isListBehind = useRef(false);
  const isReplacingThread = useRef(false);
  const beforeSearch = useRef<string | null>(null);

  useEffect(() => {
    const before = shown.current;
    shown.current = { list, threadId };
    if (!isSearch) beforeSearch.current = url;
    if (!threadId) isListBehind.current = false;
    else if (!isReplacingThread.current) isListBehind.current = before?.list === list && !before.threadId;
    isReplacingThread.current = false;
  }, [url]);

  const showThread = (path: string) => {
    isReplacingThread.current = threadId !== null;
    route(path, threadId !== null);
  };
  const showSearch = (wanted: SearchChoice, isReplacing: boolean) =>
    route(mailPath(mailboxId, SEARCH, null, writeSearch(wanted)), isReplacing);

  return {
    choice,
    search,
    go: (wantedView, wantedThread, isReplacing = false) => {
      const isSameView = wantedView === view;
      if (isSameView && threadId && !wantedThread && isListBehind.current) return back();
      const path = mailPath(mailboxId, wantedView, wantedThread, isSameView ? search : '');
      if (wantedThread && isSameView) return showThread(path);
      route(path, isReplacing || (isSameView && threadId !== null));
    },
    openRow: (row) => showThread(mailPath(row.mailboxId, view, row.threadId, search)),
    startSearch: (words) => showSearch({ ...choice, words }, isSearch),
    changeSearch: (change) => showSearch({ ...choice, ...change }, true),
    leaveSearch: () => route(beforeSearch.current ?? mailPath(mailboxId), true),
  };
}
