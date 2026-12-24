import { Show, derived } from 'eggmail-ui';
import type { Child, Live, Loaded } from 'eggmail-ui';
import { ProblemBanner } from './Banner';
import { LoadingLines } from './Placeholder';

interface WhenLoadedProps<T> {
  of: Pick<Loaded<T>, 'data' | 'error' | 'reload'>;
  class?: string;
  children: (data: Live<T>) => Child;
}

export function WhenLoaded<T>({ of, class: extra, children }: WhenLoadedProps<T>) {
  const hasFailed = derived(() => of.error() !== undefined);
  const waiting = () => (
    <div class={extra}>{() => (hasFailed() ? <ProblemBanner error={of.error} onRetry={of.reload} /> : <LoadingLines />)}</div>
  );
  const isOutdated = derived(() => hasFailed() && of.data() !== undefined);
  return (
    <>
      {() => isOutdated() && <ProblemBanner error={of.error} onRetry={of.reload} />}
      <Show when={of.data} otherwise={waiting}>
        {children}
      </Show>
    </>
  );
}
