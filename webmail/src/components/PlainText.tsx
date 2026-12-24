import type { Child } from 'eggmail-ui';
import { useText } from '../i18n';
import { blocksOf, partsOf } from '../lib/plainText';
import { COMPOSE_PATH } from '../lib/sanitize';

function linked(text: string, onCompose: (link: string) => void): Child {
  return partsOf(text).map((part) => {
    const { address } = part;
    if (!address) return part.text;
    if (!address.startsWith(COMPOSE_PATH)) {
      return (
        <a href={address} target="_blank" rel="noopener noreferrer nofollow">
          {part.text}
        </a>
      );
    }
    const compose = (event: MouseEvent) => {
      event.preventDefault();
      event.stopPropagation();
      onCompose(decodeURIComponent(address.slice(COMPOSE_PATH.length)));
    };
    return (
      <a href={address} onClick={compose}>
        {part.text}
      </a>
    );
  });
}

export function PlainText({ text, onCompose }: { text: string; onCompose: (link: string) => void }) {
  const { reader } = useText();
  const blocks = blocksOf(text);
  const last = blocks.length - 1;
  return (
    <div class="plain-text">
      {blocks.map((block, index) => {
        const content = linked(block.text, onCompose);
        if (!block.isQuote || index !== last || index === 0) {
          return <div class={block.isQuote ? 'plain-quote' : undefined}>{content}</div>;
        }
        return (
          <details>
            <summary aria-label={reader.quoted}>•••</summary>
            <div class="plain-quote">{content}</div>
          </details>
        );
      })}
    </div>
  );
}
