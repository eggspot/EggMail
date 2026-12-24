import { nodesOf } from './elements';
import type { Child } from './elements';
import { Scope, currentScope, onEnd } from './scope';
import { state, untracked } from './state';

interface GuardProps {
  failed: (error: unknown, retry: () => void) => Child;
  children: () => Child;
}

export function Guard({ failed, children }: GuardProps): Child {
  const problem = state<{ error: unknown } | null>(null);
  const owner = currentScope();
  return () => {
    const found = problem();
    if (found) return untracked(() => failed(found.error, () => problem.set(null)));
    const scope = new Scope(owner);
    onEnd(() => scope.end());
    scope.onFailure = (error) => problem.set({ error });
    try {
      return scope.run(() => untracked(() => nodesOf(children())));
    } catch (error) {
      problem.set({ error });
      return null;
    }
  };
}
