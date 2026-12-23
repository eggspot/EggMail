import { useText } from '../i18n';
import { blocksOf, partsOf } from '../lib/plainText';
import { COMPOSE_PATH } from '../lib/sanitize';

function LinkedText({ text, onCompose }: { text: string; onCompose: (link: string) => void }) {
  return (
    <>
      {partsOf(text).map((part, index) => {
        const { address } = part;
        if (!address) return part.text;
        if (!address.startsWith(COMPOSE_PATH)) {
          return (
            <a key={index} href={address} target="_blank" rel="noopener noreferrer nofollow">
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
          <a key={index} href={address} onClick={compose}>
            {part.text}
          </a>
        );
      })}
    </>
  );
}

export function PlainText({ text, onCompose }: { text: string; onCompose: (link: string) => void }) {
  const { reader } = useText();
  const blocks = blocksOf(text);
  const last = blocks.length - 1;
  return (
    <div class="plain-text">
      {blocks.map((block, index) => {
        const content = <LinkedText text={block.text} onCompose={onCompose} />;
        if (!block.isQuote || index !== last || index === 0) {
          return (
            <div key={index} class={block.isQuote ? 'plain-quote' : undefined}>
              {content}
            </div>
          );
        }
        return (
          <details key={index}>
            <summary aria-label={reader.quoted}>•••</summary>
            <div class="plain-quote">{content}</div>
          </details>
        );
      })}
    </div>
  );
}
