import { useCallback, useEffect, useRef, useState } from 'preact/hooks';
import { isAbort } from '../api/mail';

export interface Loaded<T> {
  data: T | undefined;
  error: unknown;
  isLoading: boolean;
  reload: () => void;
  setData: (data: T) => void;
}

export function useLoaded<T>(load: (signal: AbortSignal) => Promise<T>, dependencies: unknown[]): Loaded<T> {
  const [data, setData] = useState<T | undefined>(undefined);
  const [error, setError] = useState<unknown>(undefined);
  const [isLoading, setIsLoading] = useState(true);
  const [round, setRound] = useState(0);
  const latest = useRef(load);
  latest.current = load;

  useEffect(() => {
    const stop = new AbortController();
    setIsLoading(true);
    latest
      .current(stop.signal)
      .then((value) => {
        if (stop.signal.aborted) return;
        setData(() => value);
        setError(undefined);
      })
      .catch((problem: unknown) => {
        if (!stop.signal.aborted && !isAbort(problem)) setError(problem);
      })
      .finally(() => {
        if (!stop.signal.aborted) setIsLoading(false);
      });
    return () => stop.abort();
  }, [...dependencies, round]);

  const reload = useCallback(() => setRound((count) => count + 1), []);
  return { data, error, isLoading, reload, setData: useCallback((value: T) => setData(() => value), []) };
}

export interface Action<A extends unknown[], R> {
  run: (...args: A) => Promise<R | undefined>;
  isBusy: boolean;
  error: unknown;
  clearError: () => void;
}

export function useAction<A extends unknown[], R>(act: (...args: A) => Promise<R>): Action<A, R> {
  const [isBusy, setIsBusy] = useState(false);
  const [error, setError] = useState<unknown>(undefined);
  const latest = useRef(act);
  latest.current = act;
  const isShown = useRef(true);
  useEffect(() => {
    isShown.current = true;
    return () => {
      isShown.current = false;
    };
  }, []);

  const run = useCallback(async (...args: A) => {
    setIsBusy(true);
    setError(undefined);
    try {
      return await latest.current(...args);
    } catch (problem) {
      if (isShown.current && !isAbort(problem)) setError(problem);
      return undefined;
    } finally {
      if (isShown.current) setIsBusy(false);
    }
  }, []);

  return { run, isBusy, error, clearError: useCallback(() => setError(undefined), []) };
}

export function useInterval(callback: () => void, milliseconds: number, isOn = true): void {
  const latest = useRef(callback);
  latest.current = callback;
  useEffect(() => {
    if (!isOn) return;
    const timer = setInterval(() => latest.current(), milliseconds);
    return () => clearInterval(timer);
  }, [milliseconds, isOn]);
}

export function useTitle(title: string): void {
  useEffect(() => {
    document.title = title ? `${title} - EggMail` : 'EggMail';
  }, [title]);
}
