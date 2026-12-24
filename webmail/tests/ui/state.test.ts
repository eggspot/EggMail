import { describe, expect, it } from 'vitest';
import { batch, derived, effect, onEnd, state, untracked } from 'eggmail-ui';
import { Scope } from '../../../web-shared/ui/scope';

function seen<T>(read: () => T): T[] {
  const values: T[] = [];
  effect(() => {
    values.push(read());
  });
  return values;
}

describe('live values', () => {
  it('tell only those who read them, and only when they change', () => {
    const [first, second] = [state(1), state(10)];
    const values = seen(first);
    second.set(11);
    first.set(1);
    first.set(2);
    expect(values).toEqual([1, 2]);
  });

  it('are worked out once for a change of several', () => {
    const [first, second] = [state(1), state(2)];
    const sums = seen(() => first() + second());
    batch(() => {
      first.set(10);
      second.set(20);
    });
    expect(sums).toEqual([3, 30]);
  });

  it('that are derived stay quiet while their result is the same', () => {
    const count = state(1);
    const isMany = derived(() => count() > 5);
    const values = seen(isMany);
    count.set(2);
    count.set(6);
    count.set(7);
    expect(values).toEqual([false, true]);
  });

  it('never show a mixture of old and new', () => {
    const count = state(1);
    const double = derived(() => count() * 2);
    const text = derived(() => `${count()}:${double()}`);
    const texts = seen(text);
    count.set(2);
    expect(texts).toEqual(['1:2', '2:4']);
  });

  it('are followed anew at every run', () => {
    const [isLong, short, long] = [state(false), state('a'), state('aaa')];
    const texts = seen(() => (isLong() ? long() : short()));
    long.set('bbb');
    isLong.set(true);
    short.set('b');
    expect(texts).toEqual(['a', 'bbb']);
  });

  it('can be read without being followed', () => {
    const count = state(1);
    const values = seen(() => untracked(count));
    count.set(2);
    expect(values).toEqual([1]);
  });

  it('that change themselves for ever are refused', () => {
    const count = state(0);
    expect(() => effect(() => count.set(count() + 1))).toThrow('again and again');
  });
});

describe('the end of a part', () => {
  it('stops its effects and runs its endings, the newest first', () => {
    const scope = new Scope(null);
    const count = state(0);
    const log: string[] = [];
    scope.run(() => {
      onEnd(() => log.push('first'));
      effect(() => {
        const now = count();
        log.push(`run ${now}`);
        onEnd(() => log.push(`end ${now}`));
      });
    });
    count.set(1);
    scope.end();
    count.set(2);
    expect(log).toEqual(['run 0', 'end 0', 'run 1', 'end 1', 'first']);
  });

  it('ends the parts inside', () => {
    const outer = new Scope(null);
    const inner = outer.run(() => new Scope());
    outer.end();
    expect(inner.isEnded).toBe(true);
  });
});
