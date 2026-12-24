import { Show, derived, effect, onEnd, state, untracked } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { useText } from '../i18n';
import { observed } from '../lib/observable';
import { cleanMail } from '../lib/sanitize';
import type { CleanMail } from '../lib/sanitize';
import type { OpenDraft } from '../state/openDraft';
import { LinkButton } from './Button';
import { MessageFrame } from './MessageFrame';
import { LoadingLines } from './Placeholder';

export function QuotePreview({ draft, onEdit }: { draft: OpenDraft; onEdit: () => void }) {
  const { composer } = useText();
  const quote = observed(draft, (state) => state.quote);
  const hasQuote = derived(() => quote() !== null);
  const isShown = state(false);
  const toggleLabel = () => (isShown() ? composer.hideQuote : composer.showQuote);
  return (
    <Show when={hasQuote}>
      {() => (
        <div class="quote-preview">
          <div class="quote-tools">
            <button
              type="button"
              class="quote-toggle"
              aria-expanded={isShown}
              aria-label={toggleLabel}
              title={toggleLabel}
              onClick={() => isShown.update((wasShown) => !wasShown)}
            >
              •••
            </button>
            <Show when={isShown}>
              {() => (
                <>
                  <LinkButton onClick={onEdit}>{composer.editQuote}</LinkButton>
                  <LinkButton onClick={() => draft.setQuote(null)}>{composer.removeQuote}</LinkButton>
                </>
              )}
            </Show>
          </div>
          <Show when={isShown}>{() => <Quote draft={draft} quote={() => quote() ?? ''} />}</Show>
        </div>
      )}
    </Show>
  );
}

function Quote({ draft, quote }: { draft: OpenDraft; quote: Live<string> }) {
  const { composer, reader } = useText();
  const clean = state<CleanMail | null>(null);
  const images = state<ReadonlyMap<string, string>>(new Map());
  const isClean = derived(() => clean() !== null);

  effect(() => {
    let isStopped = false;
    const made: string[] = [];
    onEnd(() => {
      isStopped = true;
      made.forEach((address) => URL.revokeObjectURL(address));
    });
    const show = async (html: string) => {
      const cleaned = await cleanMail(html, { allowRemoteImages: false, blockedLabel: reader.imageBlocked });
      if (isStopped) return;
      clean.set(cleaned);
      for (const contentId of cleaned.inlineImages) {
        const file = await draft.inlineImage(contentId).catch(() => null);
        if (isStopped || !file) continue;
        const address = URL.createObjectURL(file);
        made.push(address);
        images.update((known) => new Map(known).set(contentId, address));
      }
    };
    const html = quote();
    void untracked(() => show(html));
  });

  return () =>
    isClean() ? (
      <MessageFrame
        html={() => clean()?.html ?? ''}
        title={composer.quoteTitle}
        hasOwnColors={() => clean()?.hasOwnColors ?? false}
        showsRemoteImages={false}
        imageAddresses={images}
        onCompose={() => undefined}
      />
    ) : (
      <LoadingLines />
    );
}
