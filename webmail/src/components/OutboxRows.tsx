import { useFormats, useText } from '../i18n';
import { textOfHtml } from '../lib/htmlText';
import { problemText } from '../lib/errors';
import { useObserved, useVersion } from '../lib/observable';
import { nameOf } from '../lib/people';
import { useApp } from '../state/app';
import type { Outgoing } from '../state/outbox';
import { Avatar } from './Avatar';
import { Button, IconButton } from './Button';
import { Icon } from './Icon';
import { ListSection } from './ThreadRow';

const SNIPPET_CHARS = 160;

export function OutboxRows({ mailboxId }: { mailboxId: string }) {
  const { outbox } = useApp();
  const texts = useText();
  useVersion(outbox);
  const items = outbox.items.filter((item) => item.draft.mailboxId === mailboxId && item.state !== 'undoable');
  if (!items.length) return null;
  return (
    <>
      <ListSection>{`${texts.outbox} · ${items.length}`}</ListSection>
      {items.map((item) => (
        <OutgoingRow item={item} key={item.key} />
      ))}
    </>
  );
}

function OutgoingRow({ item }: { item: Outgoing }) {
  const { composing, dialogs, outbox } = useApp();
  const texts = useText();
  const { clock } = useFormats();
  const { fields } = item.draft;
  const people = [...fields.to, ...fields.cc, ...fields.bcc];
  const hasFailed = item.state === 'failed';
  const isSending = item.state === 'sending';
  const { list, outgoing, actions } = texts;
  const open = () => {
    if (isSending) return;
    const title = hasFailed ? outgoing.failedTitle : outgoing.waitingTitle;
    dialogs.show(title, (close) => <OutgoingChoices itemKey={item.key} close={close} />);
  };
  return (
    <li class={`thread${hasFailed ? ' is-failed' : ''}`}>
      <button type="button" class="thread-link" aria-label={[list.to(people.map(nameOf).join(', ')), fields.subject].join(', ')} onClick={open} />
      <span class="thread-lead">
        <Avatar person={people[0] ?? null} />
      </span>
      <div class="thread-top">
        <span class="thread-from">{list.to(people.map(nameOf).join(', '))}</span>
        <time class="thread-time">{hasFailed ? list.notSent : clock(item.queuedAt)}</time>
      </div>
      <div class="thread-subject">
        <span class={`tag ${hasFailed ? 'tag-bad' : 'tag-warn'}`}>
          <Icon name={hasFailed ? 'alert' : isSending ? 'spinner' : 'clock'} size="sm" />
          {hasFailed ? list.failedTag : isSending ? list.sending : list.waitingToSend}
        </span>
        <span>{fields.subject || list.noSubject}</span>
      </div>
      <div class="thread-bottom">
        <span class="thread-snippet">
          {hasFailed ? problemText(item.error, texts) : textOfHtml(item.draft.currentHtml).slice(0, SNIPPET_CHARS)}
        </span>
        <span class="thread-marks">{item.draft.attached().length > 0 && <Icon name="clip" size="sm" />}</span>
      </div>
      {!isSending && (
        <div class="thread-actions">
          {hasFailed && <IconButton icon="refresh" label={texts.tryAgain} onClick={() => outbox.retry(item.key)} />}
          <IconButton icon="pencil" label={texts.edit} onClick={() => composing.takeBack(item.key)} />
          <IconButton icon="trash" label={actions.delete} onClick={() => void composing.discardOutgoing(item.key)} />
        </div>
      )}
    </li>
  );
}

function OutgoingChoices({ itemKey, close }: { itemKey: string; close: () => void }) {
  const { composing, outbox } = useApp();
  const texts = useText();
  const item = useObserved(outbox, (state) => state.items.find((each) => each.key === itemKey));
  if (!item) return null;
  const hasFailed = item.state === 'failed';
  const { outgoing } = texts;
  const then = (act: () => unknown) => () => {
    close();
    void act();
  };
  return (
    <>
      <h2>{hasFailed ? outgoing.failedTitle : outgoing.waitingTitle}</h2>
      <p>{hasFailed ? problemText(item.error, texts) : outgoing.waitingText}</p>
      <div class="button-row button-row-end">
        <Button kind="ghost" onClick={then(() => composing.discardOutgoing(itemKey))}>
          {outgoing.delete}
        </Button>
        <Button onClick={then(() => outbox.moveToDrafts(itemKey))}>{outgoing.toDrafts}</Button>
        <Button kind="primary" onClick={then(() => composing.takeBack(itemKey))}>
          {outgoing.editAgain}
        </Button>
      </div>
    </>
  );
}
