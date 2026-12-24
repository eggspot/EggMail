import type { Child } from './elements';
import { append, nodesOf, place } from './elements';
import { Scope, onEnd } from './scope';
import { batch, derived, effect, state, untracked } from './state';
import type { Live, State } from './state';

interface ShowProps<T> {
  when: Live<T | null | undefined | false>;
  otherwise?: () => Child;
  children: (value: Live<T>) => Child;
}

export function Show<T>({ when, otherwise, children }: ShowProps<T>): Child {
  const isShown = derived(() => !isNothing(when()));
  return () => {
    if (!isShown()) return otherwise && untracked(otherwise);
    let latest = untracked(when) as T;
    const value = derived(() => {
      const next = when();
      if (!isNothing(next)) latest = next as T;
      return latest;
    });
    return untracked(() => children(value));
  };
}

function isNothing(value: unknown): boolean {
  return value === null || value === undefined || value === false;
}

interface EachProps<T> {
  of: Live<readonly T[]>;
  by: (item: T) => string | number;
  empty?: () => Child;
  children: (item: Live<T>, index: Live<number>) => Child;
}

interface Row<T> {
  item: State<T>;
  index: State<number>;
  scope: Scope;
  start: Text;
  end: Text;
}

export function Each<T>({ of, by, empty, children }: EachProps<T>): Child {
  const end = document.createTextNode('');
  const holder = document.createDocumentFragment();
  holder.append(end);
  const owner = new Scope();
  let rows = new Map<string | number, Row<T>>();

  const newRow = (item: T, index: number): Row<T> => {
    const scope = owner.run(() => new Scope());
    const row = { item: state(item), index: state(index), scope, start: new Text(''), end: new Text('') };
    const content = document.createDocumentFragment();
    content.append(row.start);
    scope.run(() => append(content, children(row.item, row.index)));
    content.append(row.end);
    return row;
  };

  effect(() => {
    const items = of();
    untracked(() => {
      const next = new Map<string | number, Row<T>>();
      items.forEach((item, index) => {
        let key = by(item);
        while (next.has(key)) key = `${key}'`;
        const known = rows.get(key);
        if (known) {
          known.item.set(item);
          known.index.set(index);
        }
        next.set(key, known ?? newRow(item, index));
      });
      for (const [key, row] of rows) if (!next.has(key)) removeRow(row);
      rows = next;
      putInOrder(end, [...next.values()]);
    });
  });
  onEnd(() => {
    for (const row of rows.values()) removeRow(row);
    end.remove();
  });
  const isEmpty = derived(() => of().length === 0);
  return empty ? [holder, () => (isEmpty() ? empty() : null)] : holder;
}

function nodesBetween({ start, end }: { start: Text; end: Text }): Node[] {
  const nodes: Node[] = [];
  for (let node: Node | null = start; node; node = node === end ? null : node.nextSibling) nodes.push(node);
  return nodes;
}

function removeRow<T>(row: Row<T>): void {
  row.scope.end();
  for (const node of nodesBetween(row)) node.parentNode?.removeChild(node);
}

function putInOrder<T>(end: Text, rows: Row<T>[]): void {
  const parent = end.parentNode;
  if (!parent) return;
  let next: Node = end;
  for (let index = rows.length - 1; index >= 0; index -= 1) {
    const row = rows[index] as Row<T>;
    if (row.end.nextSibling !== next || row.end.parentNode !== parent) {
      for (const node of nodesBetween(row)) parent.insertBefore(node, next);
    }
    next = row.start;
  }
}

export function mount(parent: Element, build: () => Child): () => void {
  const scope = new Scope(null);
  const end = document.createTextNode('');
  parent.append(end);
  let nodes: Node[] = [];
  batch(() => {
    nodes = scope.run(() => nodesOf(build()));
    place(end, [], nodes);
  });
  return () => {
    scope.end();
    place(end, nodes, []);
    end.remove();
  };
}
