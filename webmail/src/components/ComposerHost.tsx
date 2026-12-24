import type { Child } from 'eggmail-ui';
import { observed } from '../lib/observable';
import { useApp } from '../state/app';
import { onDemand } from './onDemand';

export const loadComposer = () => import('./Composer');

const Composer = onDemand(loadComposer, () => null);

export function ComposerHost(): Child {
  const { composing } = useApp();
  const draft = observed(composing, (state) => state.draft);
  const size = observed(composing, (state) => state.size);
  return () => {
    const open = draft();
    if (!open) return null;
    return (
      <>
        {() => size() === 'full' && <div class="composer-scrim only-desktop" onClick={() => composing.resize('window')} />}
        <Composer draft={open} size={size} />
      </>
    );
  };
}
