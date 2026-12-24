type Ending = () => void;

let current: Scope | null = null;

export class Scope {
  private endings: Ending[] = [];
  private readonly values = new Map<symbol, unknown>();
  onFailure: ((error: unknown) => void) | null = null;
  isEnded = false;

  constructor(private readonly parent: Scope | null = current) {
    parent?.onEnd(this.endFromParent);
  }

  private readonly endFromParent = () => this.end();

  run<T>(work: () => T): T {
    const outer = current;
    current = this;
    try {
      return work();
    } finally {
      current = outer;
    }
  }

  onEnd(ending: Ending): void {
    if (this.isEnded) ending();
    else this.endings.push(ending);
  }

  end(): void {
    if (this.isEnded) return;
    this.isEnded = true;
    this.parent?.forget(this.endFromParent);
    const endings = this.endings;
    this.endings = [];
    for (let index = endings.length - 1; index >= 0; index -= 1) endings[index]?.();
  }

  private forget(ending: Ending): void {
    if (this.isEnded) return;
    const index = this.endings.lastIndexOf(ending);
    if (index >= 0) this.endings.splice(index, 1);
  }

  report(error: unknown): boolean {
    if (!this.onFailure) return this.parent?.report(error) ?? false;
    this.onFailure(error);
    return true;
  }

  provide(name: symbol, value: unknown): void {
    this.values.set(name, value);
  }

  find(name: symbol): unknown {
    return this.values.has(name) ? this.values.get(name) : this.parent?.find(name);
  }
}

export function currentScope(): Scope | null {
  return current;
}

export function onEnd(ending: Ending): void {
  if (!current) throw new Error('onEnd belongs to a part of the page.');
  current.onEnd(ending);
}

export interface Context<T> {
  provide: (value: T) => void;
  use: () => T;
}

export function createContext<T>(name: string, fallback?: T): Context<T> {
  const key = Symbol(name);
  return {
    provide(value) {
      if (!current) throw new Error(`${name} is provided by a part of the page.`);
      current.provide(key, value);
    },
    use() {
      const value = (current?.find(key) ?? fallback) as T | undefined;
      if (value === undefined) throw new Error(`${name} is missing.`);
      return value;
    },
  };
}
