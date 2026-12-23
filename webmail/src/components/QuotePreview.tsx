import { useEffect, useState } from 'preact/hooks';
import { useText } from '../i18n';
import { cleanMail } from '../lib/sanitize';
import type { CleanMail } from '../lib/sanitize';
import type { OpenDraft } from '../state/openDraft';
import { LinkButton } from './Button';
import { MessageFrame } from './MessageFrame';
import { LoadingLines } from './Placeholder';

export function QuotePreview({ draft, onEdit }: { draft: OpenDraft; onEdit: () => void }) {
  const { composer, reader } = useText();
  const { quote } = draft;
  const [isShown, setIsShown] = useState(false);
  const [clean, setClean] = useState<CleanMail | null>(null);
  const [images, setImages] = useState<Map<string, string>>(new Map());

  useEffect(() => {
    if (!isShown || quote === null) return;
    let isStopped = false;
    const made: string[] = [];
    void cleanMail(quote, { allowRemoteImages: false, blockedLabel: reader.imageBlocked }).then(async (cleaned) => {
      if (isStopped) return;
      setClean(cleaned);
      for (const contentId of cleaned.inlineImages) {
        const file = await draft.inlineImage(contentId).catch(() => null);
        if (isStopped || !file) continue;
        const address = URL.createObjectURL(file);
        made.push(address);
        setImages((known) => new Map(known).set(contentId, address));
      }
    });
    return () => {
      isStopped = true;
      made.forEach((address) => URL.revokeObjectURL(address));
    };
  }, [draft, quote, isShown, reader]);

  if (quote === null) return null;
  return (
    <div class="quote-preview">
      <div class="quote-tools">
        <button
          type="button"
          class="quote-toggle"
          aria-expanded={isShown}
          aria-label={isShown ? composer.hideQuote : composer.showQuote}
          title={isShown ? composer.hideQuote : composer.showQuote}
          onClick={() => setIsShown(!isShown)}
        >
          •••
        </button>
        {isShown && <LinkButton onClick={onEdit}>{composer.editQuote}</LinkButton>}
        {isShown && <LinkButton onClick={() => draft.setQuote(null)}>{composer.removeQuote}</LinkButton>}
      </div>
      {isShown && !clean && <LoadingLines />}
      {isShown && clean && (
        <MessageFrame
          html={clean.html}
          title={composer.quoteTitle}
          hasOwnColors={clean.hasOwnColors}
          showsRemoteImages={false}
          imageAddresses={images}
          onCompose={() => undefined}
        />
      )}
    </div>
  );
}
