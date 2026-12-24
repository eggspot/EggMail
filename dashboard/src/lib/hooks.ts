import { useCallback, useEffect, useRef, useState } from 'preact/hooks';
import type { Page } from '../api/types';

export interface ApiState<T> {
  data: T | undefined;
  error: unknown;
  loading: boolean;
  reload: () => void;
  setData: (value: T | undefined | ((prev: T | undefined) => T | undefined)) => void;
}

export function useApi<T>(fn: (signal: AbortSignal) => Promise<T>, deps: unknown[] = []): ApiState<T> {
  const [data, setData] = useState<T | undefined>(undefined);
  const [error, setError] = useState<unknown>(undefined);
  const [loading, setLoading] = useState(true);
  const [tick, setTick] = useState(0);
  const fnRef = useRef(fn);
  fnRef.current = fn;

  useEffect(() => {
    const ctrl = new AbortController();
    let live = true;
    setLoading(true);
    fnRef
      .current(ctrl.signal)
      .then((value) => {
        if (!live) return;
        setData(value);
        setError(undefined);
      })
      .catch((e) => {
        if (!live || (e instanceof DOMException && e.name === 'AbortError')) return;
        setError(e);
      })
      .finally(() => {
        if (live) setLoading(false);
      });
    return () => {
      live = false;
      ctrl.abort();
    };
  }, [...deps, tick]);

  const reload = useCallback(() => setTick((t) => t + 1), []);
  return { data, error, loading, reload, setData };
}

export interface ActionState<A extends unknown[], R> {
  run: (...args: A) => Promise<R | undefined>;
  busy: boolean;
  error: unknown;
  clearError: () => void;
}

export function useAction<A extends unknown[], R>(fn: (...args: A) => Promise<R>): ActionState<A, R> {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(undefined);
  const fnRef = useRef(fn);
  fnRef.current = fn;
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const run = useCallback(async (...args: A) => {
    setBusy(true);
    setError(undefined);
    try {
      return await fnRef.current(...args);
    } catch (e) {
      if (mounted.current) setError(e);
      return undefined;
    } finally {
      if (mounted.current) setBusy(false);
    }
  }, []);

  return { run, busy, error, clearError: () => setError(undefined) };
}

export interface PagesState<T> {
  items: T[] | undefined;
  hasMore: boolean;
  error: unknown;
  loading: boolean;
  reload: () => void;
  more: ActionState<[], void>;
}

export function usePages<T>(load: (cursor?: string) => Promise<Page<T>>, deps: unknown[] = []): PagesState<T> {
  const first = useApi(() => load(), deps);
  const [added, setAdded] = useState<{ after: Page<T>; items: T[]; cursor?: string | null } | null>(null);
  const following = added && added.after === first.data ? added : null;
  const cursor = following ? following.cursor : first.data?.next_cursor;
  const more = useAction(async () => {
    const after = first.data;
    if (!after || !cursor) return;
    const page = await load(cursor);
    setAdded((previous) => ({
      after,
      items: [...(previous?.after === after ? previous.items : []), ...page.items],
      cursor: page.next_cursor,
    }));
  });
  useEffect(() => more.clearError(), [first.data]);
  return {
    items: first.data && [...first.data.items, ...(following?.items ?? [])],
    hasMore: !!cursor,
    error: first.error,
    loading: first.loading,
    reload: first.reload,
    more,
  };
}

export function useCooldown(): { remaining: number; start: (seconds: number) => void } {
  const [until, setUntil] = useState(0);
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    if (until <= Date.now()) return;
    const id = setInterval(() => {
      const n = Date.now();
      setNow(n);
      if (n >= until) clearInterval(id);
    }, 250);
    return () => clearInterval(id);
  }, [until]);
  const remaining = Math.max(0, Math.ceil((until - now) / 1000));
  return {
    remaining,
    start: (seconds: number) => {
      const n = Date.now();
      setNow(n);
      setUntil(n + seconds * 1000);
    },
  };
}

export function usePolling(callback: () => void | boolean | Promise<void | boolean>, ms: number, enabled = true): void {
  const cb = useRef(callback);
  cb.current = callback;
  useEffect(() => {
    if (!enabled) return;
    let stopped = false;
    const id = setInterval(async () => {
      const keepGoing = await cb.current();
      if (keepGoing === false && !stopped) {
        stopped = true;
        clearInterval(id);
      }
    }, ms);
    return () => clearInterval(id);
  }, [ms, enabled]);
}

export function useDocumentTitle(title: string): void {
  useEffect(() => {
    document.title = title ? `${title} - EggMail` : 'EggMail';
  }, [title]);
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
