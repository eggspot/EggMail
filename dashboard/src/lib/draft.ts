import { derived, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';

export interface Draft<T extends object> {
  get: <K extends keyof T>(key: K) => Live<T[K]>;
  set: <K extends keyof T>(key: K) => (value: T[K]) => void;
  changes: Live<Partial<T>>;
  count: Live<number>;
  discard: () => void;
}

const isSame = (one: unknown, other: unknown) => JSON.stringify(one) === JSON.stringify(other);

export function draftOf<T extends object>(saved: Live<T>): Draft<T> {
  const edits = state<Partial<T>>({});
  const changes = derived(() => {
    const [now, wanted] = [saved(), edits()];
    const names = (Object.keys(wanted) as (keyof T)[]).filter((name) => !isSame(now[name], wanted[name]));
    return Object.fromEntries(names.map((name) => [name, wanted[name]])) as Partial<T>;
  });
  return {
    get: (key) => () => {
      const wanted = edits();
      return key in wanted ? (wanted[key] as T[typeof key]) : saved()[key];
    },
    set: (key) => (value) => edits.update((now) => ({ ...now, [key]: value })),
    changes,
    count: derived(() => Object.keys(changes()).length),
    discard: () => edits.set({}),
  };
}
