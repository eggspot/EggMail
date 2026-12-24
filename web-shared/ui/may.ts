import type { Live } from './state';

export type May<T> = T | Live<T>;

export function read<T>(value: May<T>): T {
  return typeof value === 'function' ? (value as Live<T>)() : value;
}

export function classes(...parts: (May<string | false | null | undefined> | undefined)[]): Live<string> {
  return () =>
    parts
      .map((part) => read(part))
      .filter(Boolean)
      .join(' ');
}
