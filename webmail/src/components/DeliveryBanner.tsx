import { state } from 'eggmail-ui';
import type { Message } from '../api/types';
import { useText } from '../i18n';
import { Banner } from './Banner';
import { LinkButton } from './Button';

type Delivery = NonNullable<Message['delivery']>;
type Recipients = Delivery['recipients'];

const NOT_DELIVERED = ['failed', 'suppressed', 'expired', 'cancelled'];

export function DeliveryBanner({ delivery, onSendAgain }: { delivery: Delivery; onSendAgain: (() => void) | null }) {
  const { reader } = useText();
  const showsAll = state(false);
  const { recipients } = delivery;
  const name = delivery.state;
  const isBad = name === 'failed' || name === 'partly_delivered';
  if (!isBad && name !== 'delayed') {
    return (
      <div class="delivery-line">
        <LinkButton aria-expanded={showsAll} title={reader.showDelivery} onClick={() => showsAll.update((was) => !was)}>
          {reader.delivery[name] ?? name}
        </LinkButton>
        {() => showsAll() && <People recipients={recipients} />}
      </div>
    );
  }
  const missed = recipients.filter((recipient) => NOT_DELIVERED.includes(recipient.state));
  return (
    <Banner
      kind={isBad ? 'bad' : 'warn'}
      icon={isBad ? 'alert' : 'clock'}
      class="msg-notice"
      title={reader.delivery[name]}
      actions={
        <>
          {isBad && onSendAgain && <LinkButton onClick={onSendAgain}>{reader.sendAgain}</LinkButton>}
          {() =>
            !showsAll() &&
            missed.length < recipients.length && <LinkButton onClick={() => showsAll.set(true)}>{reader.showDelivery}</LinkButton>
          }
        </>
      }
    >
      {isBad ? reader.failedText : reader.delayedText}
      {() => <People recipients={showsAll() ? recipients : missed} />}
    </Banner>
  );
}

function People({ recipients }: { recipients: Recipients }) {
  const { reader } = useText();
  if (!recipients.length) return null;
  return (
    <ul class="delivery-list">
      {recipients.map((recipient) => (
        <li>
          <strong>{recipient.address}</strong>
          {` · ${reader.recipientStates[recipient.state] ?? recipient.state}`}
          {recipient.reason && <span class="delivery-reason">{recipient.reason}</span>}
        </li>
      ))}
    </ul>
  );
}
