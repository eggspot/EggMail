import { Show, derived, effect, state, untracked } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { mail } from '../api/mail';
import type { Contact, Mailbox, Message, MessageSummary } from '../api/types';
import { useFormats, useText } from '../i18n';
import type { Texts } from '../i18n';
import { observed } from '../lib/observable';
import { domainOf, hasAddress, nameOf } from '../lib/people';
import { useApp } from '../state/app';
import type { AnswerMode } from '../state/drafting';
import { Avatar } from './Avatar';
import { Banner, ProblemBanner } from './Banner';
import { IconButton, LinkButton } from './Button';
import { DeliveryBanner } from './DeliveryBanner';
import { Icon } from './Icon';
import { Menu, MenuItem, MenuLine, MenuLink } from './Menu';
import { MessageBody } from './MessageBody';
import { InvitationCard, ReceiptRequest, UnsubscribeLine } from './MessageExtras';
import { LoadingLines } from './Placeholder';

export interface MessageActions {
  answer: (message: Message, mode: AnswerMode) => void;
  sendAgain: (message: Message) => void;
  markUnreadFrom: ((message: MessageSummary) => void) | null;
  delete: ((message: MessageSummary) => void) | null;
  block: (message: MessageSummary) => void;
  addContact: (person: Contact) => void;
}

interface MessageCardProps {
  mailbox: Live<Mailbox>;
  summary: Live<MessageSummary>;
  isExpanded: Live<boolean>;
  isOnly: Live<boolean>;
  isInSpam: Live<boolean>;
  actions: Live<MessageActions | null>;
  onToggle: () => void;
  compose: (link: string) => void;
}

export function openedMessage(mailboxId: Live<string>, summary: Live<MessageSummary>) {
  const { store } = useApp();
  const opened = observed(store, () => store.message(summary().id));
  const message = derived(() => opened().message);
  const isNeeded = derived(() => {
    const known = message();
    if (!known) return true;
    const { kind, deliveryState, changeSequence } = summary();
    return known.changeSequence < changeSequence && kind === 'sent' && deliveryState !== known.deliveryState;
  });
  const load = () => void store.loadMessage(mailboxId(), summary().id);
  effect(() => {
    if (isNeeded()) untracked(load);
  });
  return { message, problem: derived(() => (message() ? undefined : opened().error)), retry: load };
}

function namesOf(people: Contact[], mailbox: Mailbox, texts: Texts): string {
  return people.map((person) => (hasAddress(mailbox, person.address) ? texts.me : nameOf(person))).join(', ');
}

function isOwn({ kind }: MessageSummary): boolean {
  return kind === 'sent' || kind === 'draft';
}

function MessageTime({ summary, class: screens }: { summary: MessageSummary; class?: string }) {
  const { messageTime, fullTime } = useFormats();
  const at = summary.sentAt && isOwn(summary) ? summary.sentAt : summary.receivedAt;
  return (
    <time class={screens} dateTime={at} title={fullTime(at)}>
      {messageTime(at)}
    </time>
  );
}

export function MessageCard(props: MessageCardProps): Child {
  return () => (props.isExpanded() ? <ExpandedMessage {...props} /> : <CollapsedMessage {...props} />);
}

function CollapsedMessage({ summary: shown, onToggle }: MessageCardProps) {
  const texts = useText();
  const summary = shown();
  const sender = summary.from ?? { address: texts.list.unknownSender };
  return (
    <section class="msg is-collapsed" aria-label={texts.reader.collapsed(nameOf(sender))}>
      <button class="msg-head" type="button" onClick={onToggle}>
        <Avatar person={summary.from} />
        <span class="msg-who">
          <span class="msg-from">
            <strong>{isOwn(summary) ? texts.me : nameOf(sender)}</strong>
          </span>
          <span class="msg-snippet">{summary.snippet}</span>
        </span>
        <span class="msg-meta">
          {summary.attachmentCount > 0 && <Icon name="clip" size="sm" />}
          <MessageTime summary={summary} />
        </span>
      </button>
    </section>
  );
}

function ExpandedMessage({ mailbox, summary: shown, isOnly, isInSpam, actions, onToggle, compose }: MessageCardProps) {
  const texts = useText();
  const { reader } = texts;
  const summary = shown();
  const { message, problem, retry } = openedMessage(() => mailbox().id, shown);
  const showsDetails = state(false);
  const sender = summary.from ?? { address: texts.list.unknownSender };
  const recipientText = derived(() => {
    const opened = message();
    const recipients = opened ? [...opened.to, ...opened.cc, ...opened.bcc] : shown().recipients;
    return recipients.length ? reader.to(namesOf(recipients, mailbox(), texts)) : reader.toNobody;
  });
  const isLoading = derived(() => !message() && problem() === undefined);
  const possible = derived(() => {
    const [allowed, opened] = [actions(), message()];
    return allowed && opened && { actions: allowed, message: opened };
  });
  const detailed = derived(() => (showsDetails() ? message() : null));
  return (
    <section class="msg" aria-label={reader.frameTitle(nameOf(sender))}>
      <div class="msg-head">
        {() =>
          isOnly() ? (
            <Avatar person={summary.from} size="lg" />
          ) : (
            <button type="button" class="avatar-btn" aria-label={reader.collapsed(nameOf(sender))} onClick={onToggle}>
              <Avatar person={summary.from} size="lg" />
            </button>
          )
        }
        <div class="msg-who">
          <div class="msg-from">
            <strong>{nameOf(sender)}</strong>
            {sender.name && <span>{`<${sender.address}>`}</span>}
            {summary.isExternal && <span class="tag" title={reader.externalText}>{reader.external}</span>}
          </div>
          <div class="msg-line">
            <button
              class="msg-to"
              type="button"
              aria-expanded={showsDetails}
              onClick={() => showsDetails.update((wasShown) => !wasShown)}
            >
              <span class="truncate">{recipientText}</span>
              <Icon name={() => (showsDetails() ? 'chevron-up' : 'chevron-down')} size="sm" />
            </button>
            <MessageTime summary={summary} class="only-phone" />
          </div>
        </div>
        <div class="msg-meta">
          <MessageTime summary={summary} class="only-desktop" />
          <Show when={possible}>
            {(now) => (
              <IconButton
                class="only-desktop"
                icon="reply"
                label={reader.reply}
                onClick={() => now().actions.answer(now().message, 'reply')}
              />
            )}
          </Show>
          <MessageMenu mailbox={mailbox} summary={shown} message={message} actions={actions} />
        </div>
      </div>
      {() => {
        const opened = detailed();
        return opened && <MessageDetails message={opened} />;
      }}
      {() => <Warnings message={message()} isInSpam={isInSpam()} />}
      {() => {
        const opened = message();
        if (!opened) return null;
        const parts = { mailboxId: untracked(mailbox).id, message: opened, canAct: () => actions() !== null };
        return (
          <>
            <ReceiptRequest {...parts} />
            {opened.hasInvitation && <InvitationCard {...parts} />}
            <UnsubscribeLine {...parts} compose={compose} />
          </>
        );
      }}
      {() => {
        const opened = message();
        if (!opened?.delivery) return null;
        const sendAgain = actions() ? () => actions()?.sendAgain(opened) : null;
        return <DeliveryBanner delivery={opened.delivery} onSendAgain={sendAgain} />;
      }}
      <Show when={message}>
        {(opened) => (
          <MessageBody mailboxId={() => mailbox().id} message={opened} origin={isOwn(summary) ? 'own' : 'received'} onCompose={compose} />
        )}
      </Show>
      {() =>
        isLoading() && (
          <div class="mail-body">
            <LoadingLines />
          </div>
        )
      }
      <ProblemBanner class="msg-notice" error={problem} onRetry={retry} />
    </section>
  );
}

function Warnings({ message, isInSpam }: { message: Message | null; isInSpam: boolean }) {
  const { reader } = useText();
  if (!message || message.kind === 'sent' || message.kind === 'draft') return null;
  const domain = message.from ? domainOf(message.from.address) : '';
  if (message.verdict?.dmarc === 'fail' && domain) {
    return (
      <Banner kind="bad" class="msg-notice" title={reader.suspicious}>
        {reader.suspiciousText(domain)}
      </Banner>
    );
  }
  return isInSpam ? (
    <Banner kind="warn" class="msg-notice">
      {reader.spam}
    </Banner>
  ) : null;
}

interface MessageMenuProps {
  mailbox: Live<Mailbox>;
  summary: Live<MessageSummary>;
  message: Live<Message | null>;
  actions: Live<MessageActions | null>;
}

function MessageMenu({ mailbox, summary, message, actions }: MessageMenuProps) {
  const { actions: words } = useText();
  return (
    <Menu
      label={words.moreOfMessage}
      align="end"
      trigger={(props) => <IconButton icon="more" label={words.moreOfMessage} {...props} />}
    >
      {(close) => (
        <MessageChoices mailboxId={mailbox().id} summary={summary()} message={message()} actions={actions()} close={close} />
      )}
    </Menu>
  );
}

function MessageChoices({ mailboxId, summary, message, actions, close }: {
  mailboxId: string;
  summary: MessageSummary;
  message: Message | null;
  actions: MessageActions | null;
  close: () => void;
}) {
  const { actions: words, reader } = useText();
  const { productActions } = useApp();
  const then = (act: () => void) => () => {
    close();
    act();
  };
  return (
    <>
      {actions && message && (
        <>
          <MenuItem icon="reply" label={reader.reply} onChoose={then(() => actions.answer(message, 'reply'))} />
          <MenuItem icon="reply-all" label={reader.replyAll} onChoose={then(() => actions.answer(message, 'reply_all'))} />
          <MenuItem icon="forward" label={reader.forward} onChoose={then(() => actions.answer(message, 'forward'))} />
          <MenuLine />
        </>
      )}
      {actions?.markUnreadFrom && (
        <MenuItem icon="mail" label={words.unreadFromHere} onChoose={then(() => actions.markUnreadFrom?.(summary))} />
      )}
      {actions?.delete && (
        <MenuItem icon="trash" label={words.deleteMessage} onChoose={then(() => actions.delete?.(summary))} />
      )}
      {actions && !isOwn(summary) && summary.from && (
        <>
          <MenuItem icon="user" label={words.addContact} onChoose={then(() => summary.from && actions.addContact(summary.from))} />
          <MenuItem icon="block" label={words.block} onChoose={then(() => actions.block(summary))} />
        </>
      )}
      {productActions
        .filter(({ isShown }) => isShown?.(summary) ?? true)
        .map(({ title, run }) => (
          <MenuItem icon="external" label={title} onChoose={then(() => run(mailboxId, summary))} />
        ))}
      <MenuLink icon="download" label={words.download} href={mail.rawAddress(mailboxId, summary.id)} isDownload />
    </>
  );
}

function MessageDetails({ message }: { message: Message }) {
  const { reader } = useText();
  const { fullTime } = useFormats();
  const { details } = reader;
  const isSentByAnother = message.sender && message.sender.address.toLowerCase() !== message.from?.address.toLowerCase();
  const isPassed = message.verdict?.dmarc === 'pass' && message.from;
  const rows: [string, Contact[]][] = [
    [details.from, message.from ? [message.from] : []],
    [details.sender, isSentByAnother && message.sender ? [message.sender] : []],
    [details.replyTo, message.replyTo],
    [details.to, message.to],
    [details.cc, message.cc],
    [details.bcc, message.bcc],
  ];
  return (
    <dl class="msg-details">
      {rows
        .filter(([, people]) => people.length)
        .map(([name, people]) => (
          <div>
            <dt>{name}</dt>
            <dd>
              {people.map((person) => (
                <span class="detail-person">{person.name ? `${person.name} <${person.address}>` : person.address}</span>
              ))}
            </dd>
          </div>
        ))}
      <div>
        <dt>{details.date}</dt>
        <dd>{fullTime(message.sentAt ?? message.receivedAt)}</dd>
      </div>
      {isPassed && message.from && (
        <div>
          <dt>{details.checked}</dt>
          <dd class="is-passed">
            <Icon name="shield" size="sm" />
            {reader.passed(domainOf(message.from.address))}
          </dd>
        </div>
      )}
    </dl>
  );
}

interface DraftCardProps {
  summary: Live<MessageSummary>;
  sendsAt: Live<string | undefined>;
  canOpen: Live<boolean>;
  onOpen: () => void;
  onStop: () => void;
}

export function DraftCard({ summary, sendsAt, canOpen, onOpen, onStop }: DraftCardProps) {
  const texts = useText();
  const { messageTime, moment } = useFormats();
  const isTimed = derived(() => sendsAt() !== undefined);
  const note = () => {
    const at = sendsAt();
    return at ? texts.later.sendsAt(moment(at)) : summary().snippet || texts.reader.draftText;
  };
  return (
    <section class="msg is-collapsed is-draft" aria-label={texts.composer.draft}>
      <div class="msg-head">
        <Avatar person={summary().from} />
        <span class="msg-who">
          {() => !isTimed() && <span class="tag tag-bad">{texts.list.draft}</span>}
          <span class="msg-snippet">{note}</span>
        </span>
        <span class="msg-meta">
          <time dateTime={() => summary().receivedAt}>{() => messageTime(summary().receivedAt)}</time>
          {() => canOpen() && !isTimed() && <LinkButton onClick={onOpen}>{texts.reader.draftOpen}</LinkButton>}
          {() => canOpen() && isTimed() && <LinkButton onClick={onStop}>{texts.later.stop}</LinkButton>}
        </span>
      </div>
    </section>
  );
}
