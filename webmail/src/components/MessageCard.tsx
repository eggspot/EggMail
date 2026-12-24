import { useEffect, useState } from 'preact/hooks';
import { mail } from '../api/mail';
import type { Contact, Mailbox, Message, MessageSummary } from '../api/types';
import { useFormats, useText } from '../i18n';
import type { Texts } from '../i18n';
import { useObserved } from '../lib/observable';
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
import { LoadingLines } from './Placeholder';

export interface MessageActions {
  answer: (message: Message, mode: AnswerMode) => void;
  sendAgain: (message: Message) => void;
  markUnreadFrom: ((message: MessageSummary) => void) | null;
  delete: ((message: MessageSummary) => void) | null;
}

interface MessageCardProps {
  mailbox: Mailbox;
  summary: MessageSummary;
  isExpanded: boolean;
  isOnly: boolean;
  isInSpam: boolean;
  actions: MessageActions | null;
  onToggle: () => void;
  compose: (link: string) => void;
}

export function useMessage(mailboxId: string, summary: MessageSummary, isWanted: boolean) {
  const { store } = useApp();
  const opened = useObserved(store, (state) => state.message(summary.id));
  const isStale = (opened.message?.changeSequence ?? -1) < summary.changeSequence;
  const hasMoved = summary.kind === 'sent' && summary.deliveryState !== opened.message?.deliveryState;
  useEffect(() => {
    if (isWanted && (!opened.message || (isStale && hasMoved))) void store.loadMessage(mailboxId, summary.id);
  }, [store, mailboxId, summary.id, isWanted, isStale, hasMoved]);
  return { ...opened, retry: () => void store.loadMessage(mailboxId, summary.id) };
}

function namesOf(people: Contact[], mailbox: Mailbox, texts: Texts): string {
  return people.map((person) => (hasAddress(mailbox, person.address) ? texts.me : nameOf(person))).join(', ');
}

export function MessageCard(props: MessageCardProps) {
  const { mailbox, summary, isExpanded, isOnly, isInSpam, actions, onToggle, compose } = props;
  const texts = useText();
  const { messageTime, fullTime } = useFormats();
  const { message, error, retry } = useMessage(mailbox.id, summary, isExpanded);
  const [showsDetails, setShowsDetails] = useState(false);
  const isMine = summary.kind === 'sent' || summary.kind === 'draft';
  const sender = summary.from ?? { address: texts.list.unknownSender };
  const senderName = isMine ? texts.me : nameOf(sender);
  const at = summary.sentAt && isMine ? summary.sentAt : summary.receivedAt;
  const timeFor = (screens?: string) => (
    <time class={screens} dateTime={at} title={fullTime(at)}>
      {messageTime(at)}
    </time>
  );

  if (!isExpanded) {
    return (
      <section class="msg is-collapsed" aria-label={texts.reader.collapsed(nameOf(sender))}>
        <button class="msg-head" type="button" onClick={onToggle}>
          <Avatar person={summary.from} />
          <span class="msg-who">
            <span class="msg-from">
              <strong>{senderName}</strong>
            </span>
            <span class="msg-snippet">{summary.snippet}</span>
          </span>
          <span class="msg-meta">
            {summary.attachmentCount > 0 && <Icon name="clip" size="sm" />}
            {timeFor()}
          </span>
        </button>
      </section>
    );
  }

  const recipients = message ? [...message.to, ...message.cc, ...message.bcc] : summary.recipients;
  return (
    <section class="msg" aria-label={texts.reader.frameTitle(nameOf(sender))}>
      <div class="msg-head">
        {isOnly ? (
          <Avatar person={summary.from} size="lg" />
        ) : (
          <button type="button" class="avatar-btn" aria-label={texts.reader.collapsed(nameOf(sender))} onClick={onToggle}>
            <Avatar person={summary.from} size="lg" />
          </button>
        )}
        <div class="msg-who">
          <div class="msg-from">
            <strong>{nameOf(sender)}</strong>
            {sender.name && <span>{`<${sender.address}>`}</span>}
          </div>
          <div class="msg-line">
            <button class="msg-to" type="button" aria-expanded={showsDetails} onClick={() => setShowsDetails(!showsDetails)}>
              <span class="truncate">
                {recipients.length ? texts.reader.to(namesOf(recipients, mailbox, texts)) : texts.reader.toNobody}
              </span>
              <Icon name={showsDetails ? 'chevron-up' : 'chevron-down'} size="sm" />
            </button>
            {timeFor('only-phone')}
          </div>
        </div>
        <div class="msg-meta">
          {timeFor('only-desktop')}
          {actions && message && (
            <IconButton class="only-desktop" icon="reply" label={texts.reader.reply} onClick={() => actions.answer(message, 'reply')} />
          )}
          <MessageMenu mailbox={mailbox} summary={summary} message={message} actions={actions} />
        </div>
      </div>
      {showsDetails && message && <MessageDetails message={message} />}
      <Warnings message={message} isInSpam={isInSpam} />
      {message?.delivery && (
        <DeliveryBanner delivery={message.delivery} onSendAgain={actions && (() => actions.sendAgain(message))} />
      )}
      {message && <MessageBody mailbox={mailbox} message={message} origin={isMine ? 'own' : 'received'} onCompose={compose} />}
      {!message && error === undefined && (
        <div class="mail-body">
          <LoadingLines />
        </div>
      )}
      {!message && error !== undefined && <ProblemBanner class="msg-notice" error={error} onRetry={retry} />}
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
  mailbox: Mailbox;
  summary: MessageSummary;
  message: Message | null;
  actions: MessageActions | null;
}

function MessageMenu({ mailbox, summary, message, actions }: MessageMenuProps) {
  const { actions: words, reader } = useText();
  return (
    <Menu
      label={words.moreOfMessage}
      align="end"
      trigger={(props) => <IconButton icon="more" label={words.moreOfMessage} {...props} />}
    >
      {(close) => {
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
            <MenuLink icon="download" label={words.download} href={mail.rawAddress(mailbox.id, summary.id)} isDownload />
          </>
        );
      }}
    </Menu>
  );
}

function People({ people }: { people: Contact[] }) {
  return (
    <>
      {people.map((person, index) => (
        <span key={index} class="detail-person">
          {person.name ? `${person.name} <${person.address}>` : person.address}
        </span>
      ))}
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
          <div key={name}>
            <dt>{name}</dt>
            <dd>
              <People people={people} />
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

export function DraftCard({ summary, onOpen }: { summary: MessageSummary; onOpen: (() => void) | null }) {
  const texts = useText();
  const { messageTime } = useFormats();
  return (
    <section class="msg is-collapsed is-draft" aria-label={texts.composer.draft}>
      <div class="msg-head">
        <Avatar person={summary.from} />
        <span class="msg-who">
          <span class="tag tag-bad">{texts.list.draft}</span>
          <span class="msg-snippet">{summary.snippet || texts.reader.draftText}</span>
        </span>
        <span class="msg-meta">
          <time dateTime={summary.receivedAt}>{messageTime(summary.receivedAt)}</time>
          {onOpen && <LinkButton onClick={onOpen}>{texts.reader.draftOpen}</LinkButton>}
        </span>
      </div>
    </section>
  );
}
