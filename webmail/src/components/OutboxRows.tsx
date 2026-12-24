import { Each, Show, classes, derived } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { useFormats, useText } from '../i18n';
import { textOfHtml } from '../lib/htmlText';
import { problemText } from '../lib/errors';
import { observed } from '../lib/observable';
import { nameOf } from '../lib/people';
import { useApp } from '../state/app';
import type { Outgoing } from '../state/outbox';
import { Avatar } from './Avatar';
import { Button, IconButton } from './Button';
import { Icon } from './Icon';
import { ListSection } from './ThreadRow';

const SNIPPET_CHARS = 160;

export function OutboxRows({ mailboxId }: { mailboxId: Live<string> }) {
  const { outbox } = useApp();
  const texts = useText();
  const isListed = (item: Outgoing) => item.draft.mailboxId === mailboxId() && item.state !== 'undoable';
  const items = observed(outbox, (state) => state.items.filter(isListed));
  const count = derived(() => items().length);
  const hasSome = derived(() => count() > 0);
  return (
    <>
      <Show when={hasSome}>{() => <ListSection>{() => `${texts.outbox} · ${count()}`}</ListSection>}</Show>
      <Each of={items} by={(item) => item.key}>
        {(item) => <OutgoingRow item={item} />}
      </Each>
    </>
  );
}

function OutgoingRow({ item }: { item: Live<Outgoing> }) {
  const { composing, dialogs, outbox } = useApp();
  const texts = useText();
  const { clock } = useFormats();
  const { list, outgoing, actions } = texts;
  const { key, draft, queuedAt } = item();
  const { fields } = draft;
  const people = [...fields.to, ...fields.cc, ...fields.bcc];
  const names = list.to(people.map(nameOf).join(', '));
  const snippet = textOfHtml(draft.currentHtml).slice(0, SNIPPET_CHARS);
  const hasFailed = derived(() => item().state === 'failed');
  const isSending = derived(() => item().state === 'sending');
  const isIdle = derived(() => !isSending());
  const open = () => {
    if (isSending()) return;
    const title = hasFailed() ? outgoing.failedTitle : outgoing.waitingTitle;
    dialogs.show(title, (close) => <OutgoingChoices itemKey={key} close={close} />);
  };
  return (
    <li class={classes('thread', () => hasFailed() && 'is-failed')}>
      <button type="button" class="thread-link" aria-label={[names, fields.subject].join(', ')} onClick={open} />
      <span class="thread-lead">
        <Avatar person={people[0] ?? null} />
      </span>
      <div class="thread-top">
        <span class="thread-from">{names}</span>
        <time class="thread-time">{() => (hasFailed() ? list.notSent : clock(queuedAt))}</time>
      </div>
      <div class="thread-subject">
        <span class={classes('tag', () => (hasFailed() ? 'tag-bad' : 'tag-warn'))}>
          <Icon name={() => (hasFailed() ? 'alert' : isSending() ? 'spinner' : 'clock')} size="sm" />
          {() => (hasFailed() ? list.failedTag : isSending() ? list.sending : list.waitingToSend)}
        </span>
        <span>{fields.subject || list.noSubject}</span>
      </div>
      <div class="thread-bottom">
        <span class="thread-snippet">{() => (hasFailed() ? problemText(item().error, texts) : snippet)}</span>
        <span class="thread-marks">{draft.attached().length > 0 && <Icon name="clip" size="sm" />}</span>
      </div>
      <Show when={isIdle}>
        {() => (
          <div class="thread-actions">
            <Show when={hasFailed}>
              {() => <IconButton icon="refresh" label={texts.tryAgain} onClick={() => outbox.retry(key)} />}
            </Show>
            <IconButton icon="pencil" label={texts.edit} onClick={() => composing.takeBack(key)} />
            <IconButton icon="trash" label={actions.delete} onClick={() => void composing.discardOutgoing(key)} />
          </div>
        )}
      </Show>
    </li>
  );
}

function OutgoingChoices({ itemKey, close }: { itemKey: string; close: () => void }) {
  const { composing, outbox } = useApp();
  const texts = useText();
  const { outgoing } = texts;
  const item = observed(outbox, (state) => state.items.find((each) => each.key === itemKey));
  const then = (act: () => unknown) => () => {
    close();
    void act();
  };
  return (
    <Show when={item}>
      {(shown) => (
        <>
          <h2>{() => (shown().state === 'failed' ? outgoing.failedTitle : outgoing.waitingTitle)}</h2>
          <p>{() => (shown().state === 'failed' ? problemText(shown().error, texts) : outgoing.waitingText)}</p>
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
      )}
    </Show>
  );
}
