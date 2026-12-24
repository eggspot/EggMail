import { Scope, currentScope } from './scope';

export type Live<T> = () => T;

export interface State<T> extends Live<T> {
  set: (value: T) => void;
  update: (change: (value: T) => T) => void;
}

const MOST_ROUNDS = 100;

let reader: Reader | null = null;
let batches = 0;
let created = 0;
let waiting = new Set<Effect>();
let shown: (() => void)[] = [];

abstract class Source {
  version = 0;
  readonly readers = new Set<Reader>();

  refresh(): void {}

  protected track(): void {
    if (!reader || reader.seen.has(this)) return;
    reader.seen.set(this, this.version);
    this.readers.add(reader);
  }

  protected tellReaders(): void {
    for (const each of [...this.readers]) each.onChange();
  }
}

class Reader {
  seen = new Map<Source, number>();

  constructor(readonly onChange: () => void) {}

  collect<T>(work: () => T): T {
    const [outer, before] = [reader, this.seen];
    this.seen = new Map();
    reader = this;
    try {
      return work();
    } finally {
      reader = outer;
      for (const source of before.keys()) if (!this.seen.has(source)) source.readers.delete(this);
    }
  }

  hasNews(): boolean {
    for (const [source, version] of this.seen) {
      source.refresh();
      if (source.version !== version) return true;
    }
    return false;
  }

  leave(): void {
    for (const source of this.seen.keys()) source.readers.delete(this);
    this.seen.clear();
  }
}

class Value<T> extends Source {
  constructor(private value: T) {
    super();
  }

  read(): T {
    this.track();
    return this.value;
  }

  write(value: T): void {
    if (Object.is(value, this.value)) return;
    this.value = value;
    this.version += 1;
    batch(() => this.tellReaders());
  }

  peek(): T {
    return this.value;
  }
}

class Derived<T> extends Source {
  private value: T | undefined;
  private isStale = true;
  private readonly reads = new Reader(() => {
    if (this.isStale) return;
    this.isStale = true;
    this.tellReaders();
  });

  constructor(private readonly work: () => T) {
    super();
    currentScope()?.onEnd(() => this.reads.leave());
  }

  override refresh(): void {
    if (!this.isStale) return;
    this.isStale = false;
    if (this.version > 0 && !this.reads.hasNews()) return;
    const value = this.reads.collect(this.work);
    if (this.version > 0 && Object.is(value, this.value)) return;
    this.value = value;
    this.version += 1;
  }

  read(): T {
    this.refresh();
    this.track();
    return this.value as T;
  }
}

class Effect {
  readonly order = (created += 1);
  private scope: Scope | null = null;
  private isEnded = false;
  private readonly owner = currentScope();
  private readonly reads = new Reader(() => {
    waiting.add(this);
  });

  constructor(private readonly work: () => void) {
    this.owner?.onEnd(() => this.end());
    batch(() => this.run());
  }

  check(): void {
    if (!this.isEnded && this.reads.hasNews()) this.run();
  }

  private run(): void {
    this.scope?.end();
    const scope = new Scope(this.owner);
    this.scope = scope;
    try {
      this.reads.collect(() => scope.run(this.work));
    } catch (error) {
      if (!scope.report(error)) throw error;
    }
  }

  end(): void {
    if (this.isEnded) return;
    this.isEnded = true;
    waiting.delete(this);
    this.reads.leave();
    this.scope?.end();
  }
}

export function state<T>(initial: T): State<T> {
  const value = new Value(initial);
  return Object.assign(() => value.read(), {
    set: (next: T) => value.write(next),
    update: (change: (before: T) => T) => value.write(change(value.peek())),
  });
}

export function derived<T>(work: () => T): Live<T> {
  const value = new Derived(work);
  return () => value.read();
}

export function effect(work: () => void): () => void {
  const started = new Effect(work);
  return () => started.end();
}

export function untracked<T>(work: () => T): T {
  const outer = reader;
  reader = null;
  try {
    return work();
  } finally {
    reader = outer;
  }
}

export function batch<T>(work: () => T): T {
  batches += 1;
  try {
    return work();
  } finally {
    batches -= 1;
    if (batches === 0) settle();
  }
}

export function onShown(work: () => void): void {
  const scope = currentScope();
  shown.push(() => {
    if (!scope) work();
    else if (!scope.isEnded) scope.run(() => untracked(work));
  });
}

export function settle(): void {
  if (batches > 0) return;
  batches += 1;
  try {
    for (let round = 0; waiting.size || shown.length; round += 1) {
      if (round === MOST_ROUNDS) throw new Error('A part of the page changes what it depends on, again and again.');
      const due = [...waiting].sort((a, b) => a.order - b.order);
      waiting = new Set();
      for (const each of due) each.check();
      if (waiting.size) continue;
      const works = shown;
      shown = [];
      for (const work of works) work();
    }
  } catch (error) {
    waiting = new Set();
    shown = [];
    throw error;
  } finally {
    batches -= 1;
  }
}
