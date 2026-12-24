import { kept } from './kept';
import { onEnd } from './scope';
import { batch, effect, state } from './state';
import type { Live } from './state';

export interface Loaded<T> {
  data: Live<T | undefined>;
  error: Live<unknown>;
  isLoading: Live<boolean>;
  reload: () => void;
  setData: (data: T | undefined) => void;
}

export function isAbort(error: unknown): boolean {
  return error instanceof DOMException && error.name === 'AbortError';
}

export function loaded<T>(load: (signal: AbortSignal) => Promise<T>): Loaded<T> {
  const data = state<T | undefined>(undefined);
  const error = state<unknown>(undefined);
  const isLoading = state(true);
  const round = state(0);
  effect(() => {
    round();
    const stop = new AbortController();
    onEnd(() => stop.abort());
    isLoading.set(true);
    load(stop.signal).then(
      (value) => {
        if (stop.signal.aborted) return;
        batch(() => {
          data.update((before) => kept(before, value));
          error.set(undefined);
          isLoading.set(false);
        });
      },
      (problem: unknown) => {
        if (stop.signal.aborted) return;
        batch(() => {
          if (!isAbort(problem)) error.set(problem);
          isLoading.set(false);
        });
      },
    );
  });
  return { data, error, isLoading, reload: () => round.update((count) => count + 1), setData: data.set };
}

export interface Action<A extends unknown[], R> {
  run: (...args: A) => Promise<R | undefined>;
  isBusy: Live<boolean>;
  error: Live<unknown>;
  clearError: () => void;
}

export function action<A extends unknown[], R>(act: (...args: A) => Promise<R>): Action<A, R> {
  const isBusy = state(false);
  const error = state<unknown>(undefined);
  let isShown = true;
  onEnd(() => {
    isShown = false;
  });
  return {
    isBusy,
    error,
    clearError: () => error.set(undefined),
    async run(...args) {
      batch(() => {
        isBusy.set(true);
        error.set(undefined);
      });
      try {
        return await act(...args);
      } catch (problem) {
        if (isShown && !isAbort(problem)) error.set(problem);
        return undefined;
      } finally {
        if (isShown) isBusy.set(false);
      }
    },
  };
}

export function every(milliseconds: number, work: () => void, isOn: Live<boolean> = () => true): void {
  effect(() => {
    if (!isOn()) return;
    const timer = setInterval(work, milliseconds);
    onEnd(() => clearInterval(timer));
  });
}

export function listenTo<K extends keyof WindowEventMap>(
  target: EventTarget,
  type: K,
  listener: (event: WindowEventMap[K]) => void,
  options?: AddEventListenerOptions,
): void {
  target.addEventListener(type, listener as EventListener, options);
  onEnd(() => target.removeEventListener(type, listener as EventListener, options));
}
