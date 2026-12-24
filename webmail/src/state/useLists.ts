import { useEffect } from 'preact/hooks';
import { listKey } from './mail';
import type { ListQuery, MailStore } from './mail';

export interface WantedList {
  mailboxId: string;
  query: ListQuery;
}

export function useLists(store: MailStore, wanted: WantedList[]): void {
  const keys = wanted.map(({ mailboxId, query }) => listKey(mailboxId, query)).join('\n');
  useEffect(() => {
    const hides = wanted.map(({ mailboxId, query }) => store.showList(mailboxId, query));
    return () => hides.forEach((hide) => hide());
  }, [store, keys]);
}
