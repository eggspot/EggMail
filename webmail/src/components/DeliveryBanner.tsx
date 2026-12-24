import { useState } from 'preact/hooks';
import type { Message } from '../api/types';
import { useText } from '../i18n';
import { Banner } from './Banner';
import { LinkButton } from './Button';

type Delivery = NonNullable<Message['delivery']>;

export function DeliveryBanner({ delivery, onSendAgain }: { delivery: Delivery; onSendAgain: (() => void) | null }) {
  const { reader } = useText();
  const [showsAll, setShowsAll] = useState(false);
  const { state, recipients } = delivery;
  const isBad = state === 'failed' || state === 'partly_delivered';
  const listed = showsAll ? recipients : recipients.filter((one) => ['failed', 'suppressed', 'expired', 'cancelled'].includes(one.state));
  const people = listed.length > 0 && (
    <ul class="delivery-list">
      {listed.map((recipient) => (
        <li key={recipient.address}>
          <strong>{recipient.address}</strong>
          {` · ${reader.recipientStates[recipient.state] ?? recipient.state}`}
          {recipient.reason && <span class="delivery-reason">{recipient.reason}</span>}
        </li>
      ))}
    </ul>
  );
  if (!isBad && state !== 'delayed') {
    return (
      <div class="delivery-line">
        <LinkButton aria-expanded={showsAll} title={reader.showDelivery} onClick={() => setShowsAll(!showsAll)}>
          {reader.delivery[state] ?? state}
        </LinkButton>
        {showsAll && people}
      </div>
    );
  }
  return (
    <Banner
      kind={isBad ? 'bad' : 'warn'}
      icon={isBad ? 'alert' : 'clock'}
      class="msg-notice"
      title={reader.delivery[state]}
      actions={
        <>
          {isBad && onSendAgain && <LinkButton onClick={onSendAgain}>{reader.sendAgain}</LinkButton>}
          {!showsAll && listed.length < recipients.length && <LinkButton onClick={() => setShowsAll(true)}>{reader.showDelivery}</LinkButton>}
        </>
      }
    >
      {isBad ? reader.failedText : reader.delayedText}
      {people}
    </Banner>
  );
}
