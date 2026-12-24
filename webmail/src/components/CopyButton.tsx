import { onEnd, state } from 'eggmail-ui';
import { useText } from '../i18n';
import { Button } from './Button';

const SHOWN_MS = 2_000;

export function CopyButton({ text, onFail }: { text: string; onFail?: () => void }) {
  const texts = useText();
  const isCopied = state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onEnd(() => clearTimeout(timer));
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      isCopied.set(true);
      clearTimeout(timer);
      timer = setTimeout(() => isCopied.set(false), SHOWN_MS);
    } catch {
      onFail?.();
    }
  };
  return (
    <Button size="sm" icon={() => (isCopied() ? 'check' : 'copy')} onClick={() => void copy()}>
      {() => (isCopied() ? texts.copied : texts.copy)}
    </Button>
  );
}

function selectAll(event: { currentTarget: EventTarget | null }) {
  const range = document.createRange();
  range.selectNodeContents(event.currentTarget as Node);
  const selection = window.getSelection();
  selection?.removeAllRanges();
  selection?.addRange(range);
}

export function Secret({ text }: { text: string }) {
  return (
    <div class="secret">
      <code onClick={selectAll}>{text}</code>
      <CopyButton text={text} />
    </div>
  );
}
