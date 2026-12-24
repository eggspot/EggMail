import { action, batch, derived, effect, loaded, onEnd, read, state, untracked } from 'eggmail-ui';
import type { Action, Live, May } from 'eggmail-ui';
import type { Page } from '../api/types';

export interface Pages<T> {
  items: Live<T[] | undefined>;
  hasMore: Live<boolean>;
  error: Live<unknown>;
  isLoading: Live<boolean>;
  reload: () => void;
  more: Action<[], void>;
}

export function loadedPages<T>(load: (cursor?: string) => Promise<Page<T>>): Pages<T> {
  const first = loaded(() => load());
  const added = state<{ after: Page<T>; items: T[]; cursor?: string | null } | null>(null);
  const following = derived(() => {
    const pages = added();
    return pages && pages.after === first.data() ? pages : null;
  });
  const cursor = derived(() => (following() ? following()?.cursor : first.data()?.next_cursor));
  const more = action(async () => {
    const [after, from] = [first.data(), cursor()];
    if (!after || !from) return;
    const page = await load(from);
    added.update((before) => ({
      after,
      items: [...(before?.after === after ? before.items : []), ...page.items],
      cursor: page.next_cursor,
    }));
  });
  effect(() => {
    first.data();
    more.clearError();
  });
  return {
    items: derived(() => {
      const page = first.data();
      return page && [...page.items, ...(following()?.items ?? [])];
    }),
    hasMore: derived(() => !!cursor()),
    error: first.error,
    isLoading: first.isLoading,
    reload: first.reload,
    more,
  };
}

const COOLDOWN_STEP_MS = 250;

export function cooldown(): { remaining: Live<number>; start: (seconds: number) => void } {
  const until = state(0);
  const now = state(Date.now());
  effect(() => {
    const end = until();
    if (end <= Date.now()) return;
    const timer = setInterval(() => {
      now.set(Date.now());
      if (Date.now() >= end) clearInterval(timer);
    }, COOLDOWN_STEP_MS);
    onEnd(() => clearInterval(timer));
  });
  return {
    remaining: derived(() => Math.max(0, Math.ceil((until() - now()) / 1000))),
    start: (seconds) => {
      const from = Date.now();
      batch(() => {
        now.set(from);
        until.set(from + seconds * 1000);
      });
    },
  };
}

export function poll(callback: () => void | boolean | Promise<void | boolean>, ms: number, isOn: Live<boolean> = () => true): void {
  effect(() => {
    if (!isOn()) return;
    const timer = setInterval(async () => {
      if ((await untracked(callback)) === false) clearInterval(timer);
    }, ms);
    onEnd(() => clearInterval(timer));
  });
}

export function pageTitle(title: May<string>): void {
  effect(() => {
    const text = read(title);
    document.title = text ? `${text} - EggMail` : 'EggMail';
  });
}

export function safeGet(storage: 'local' | 'session', key: string): string | null {
  try {
    return (storage === 'local' ? window.localStorage : window.sessionStorage).getItem(key);
  } catch {
    return null;
  }
}

export function safeSet(storage: 'local' | 'session', key: string, value: string | null): void {
  try {
    const s = storage === 'local' ? window.localStorage : window.sessionStorage;
    if (value === null) s.removeItem(key);
    else s.setItem(key, value);
  } catch {
  }
}
