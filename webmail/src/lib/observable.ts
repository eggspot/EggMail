import { derived, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';

export class Observable {
  private readonly changes = state(0);

  protected changed(): void {
    this.changes.update((count) => count + 1);
  }

  follow(): void {
    this.changes();
  }
}

export function observed<S extends Observable, T>(source: S, look: (source: S) => T): Live<T> {
  return derived(() => {
    source.follow();
    return look(source);
  });
}
