import { useEffect, useReducer, useRef } from 'preact/hooks';

export class Observable {
  version = 0;
  private readonly listeners = new Set<() => void>();

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  protected changed(): void {
    this.version += 1;
    for (const listener of [...this.listeners]) listener();
  }
}

export function useVersion(source: Observable): number {
  return useObserved(source, (state) => state.version);
}

export function useObserved<S extends Observable, T>(source: S, read: (source: S) => T): T {
  const [, redraw] = useReducer((count: number) => count + 1, 0);
  const reader = useRef(read);
  reader.current = read;
  const value = read(source);
  const shown = useRef(value);
  shown.current = value;
  useEffect(() => {
    const check = () => {
      if (!Object.is(reader.current(source), shown.current)) redraw(undefined);
    };
    check();
    return source.subscribe(check);
  }, [source]);
  return value;
}
