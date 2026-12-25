import { action, derived, loaded, state } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { mail } from '../api/mail';
import type { Attendee, AttendeeAnswer, CalendarEvent, InvitationReply, Message } from '../api/types';
import { useFormats, useText } from '../i18n';
import { problemText } from '../lib/errors';
import { observed } from '../lib/observable';
import { nameOf } from '../lib/people';
import { CALENDAR_PATH } from '../lib/places';
import { eventTimeText } from '../lib/eventText';
import { useApp } from '../state/app';
import { Banner, ProblemBanner } from './Banner';
import { Button, LinkButton } from './Button';
import { Icon } from './Icon';

const REPLIES: InvitationReply[] = ['accepted', 'tentative', 'declined'];

interface ExtrasProps {
  mailboxId: string;
  message: Message;
  canAct: Live<boolean>;
}

export function ReceiptRequest({ mailboxId, message, canAct }: ExtrasProps) {
  const { personal, toasts } = useApp();
  const texts = useText();
  const { receipts } = texts;
  const isAnswered = state(false);
  const isAsked = observed(personal, ({ preferences }) => preferences.readReceipts === 'ask');
  const answer = async (isSent: boolean) => {
    isAnswered.set(true);
    try {
      await mail.answerReceipt(mailboxId, message.id, isSent);
      if (isSent) toasts.show(receipts.sent);
    } catch (error) {
      toasts.show(problemText(error, texts));
    }
  };
  return () => {
    if (!message.receiptAskedBy || isAnswered() || !isAsked() || !canAct()) return null;
    return (
      <Banner
        kind="info"
        class="msg-notice"
        actions={
          <>
            <LinkButton onClick={() => void answer(true)}>{receipts.send}</LinkButton>
            <LinkButton onClick={() => void answer(false)}>{receipts.no}</LinkButton>
          </>
        }
      >
        {receipts.asked(message.from ? nameOf(message.from) : message.receiptAskedBy)}
      </Banner>
    );
  };
}

interface UnsubscribeProps extends ExtrasProps {
  compose: (link: string) => void;
}

export function UnsubscribeLine({ mailboxId, message, canAct, compose }: UnsubscribeProps): Child {
  const { dialogs, toasts } = useApp();
  const texts = useText();
  const { unsubscribing } = texts;
  const { unsubscribe, from, keywords } = message;
  const isDone = state(keywords.includes('$unsubscribed'));
  const leave = action(async () => {
    const question = {
      title: unsubscribing.title,
      text: unsubscribing.text(from ? nameOf(from) : texts.list.unknownSender),
      action: unsubscribing.action,
    };
    if (!(await dialogs.confirm(question))) return;
    try {
      await mail.unsubscribe(mailboxId, message.id);
      isDone.set(true);
      toasts.show(unsubscribing.done);
    } catch (error) {
      toasts.show(problemText(error, texts));
    }
  });
  if (!unsubscribe) return null;
  const { isOneClick, mailto, page } = unsubscribe;
  const link = () => {
    if (isOneClick) return <LinkButton disabled={leave.isBusy} onClick={() => void leave.run()}>{unsubscribing.action}</LinkButton>;
    if (mailto) return <LinkButton onClick={() => compose(mailto)}>{unsubscribing.action}</LinkButton>;
    return (
      <a href={page ?? undefined} target="_blank" rel="noopener noreferrer">
        {unsubscribing.action}
      </a>
    );
  };
  return () => {
    if (isDone()) return <p class="msg-list-note muted">{unsubscribing.isDone}</p>;
    return canAct() && <p class="msg-list-note muted">{[unsubscribing.isList, ' ', link()]}</p>;
  };
}

const TONES: Record<AttendeeAnswer, string> = {
  accepted: 'tag-ok',
  tentative: 'tag-warn',
  declined: 'tag-bad',
  waiting: '',
};

export function AttendeeList({ attendees, organizer }: { attendees: Attendee[]; organizer: Attendee | null }) {
  const texts = useText();
  const { calendar } = texts;
  const isOrganizer = ({ address }: Attendee) => address.toLowerCase() === organizer?.address.toLowerCase();
  const others = attendees.filter((attendee) => !isOrganizer(attendee));
  return (
    <ul class="attendees">
      {organizer && (
        <li>
          <span>{organizer.isMe ? texts.me : nameOf(organizer)}</span>
          <span class="tag tag-info">{calendar.organizer}</span>
        </li>
      )}
      {others.map((attendee) => (
        <li>
          <span>{attendee.isMe ? texts.me : nameOf(attendee)}</span>
          <span class={`tag ${TONES[attendee.answer]}`}>{calendar.answers[attendee.answer]}</span>
        </li>
      ))}
    </ul>
  );
}

export function EventFacts({ event }: { event: CalendarEvent }) {
  const texts = useText();
  const formats = useFormats();
  const { calendar } = texts;
  return (
    <>
      <p class="event-when">
        <Icon name="clock" size="sm" />
        <span>{eventTimeText(event, formats, texts)}</span>
      </p>
      {event.isRepeating && (
        <p class="event-when">
          <Icon name="refresh" size="sm" />
          <span>{calendar.repeats}</span>
        </p>
      )}
      {event.location && (
        <p class="event-when">
          <Icon name="globe" size="sm" />
          <span>{event.location}</span>
        </p>
      )}
      {event.description && <p class="event-text">{event.description}</p>}
    </>
  );
}

export function InvitationCard({ mailboxId, message, canAct }: ExtrasProps) {
  const { language, toasts, store } = useApp();
  const texts = useText();
  const { calendar } = texts;
  const invitation = loaded(() => mail.invitation(mailboxId, message.id));
  const answer = action(async (reply: InvitationReply) => {
    await mail.answerInvitation(mailboxId, message.id, reply, language.language);
    toasts.show(calendar.answered[reply]);
    invitation.reload();
    void store.sync(mailboxId);
  });
  const known = derived(() => invitation.data());
  return () => {
    const shown = known();
    if (!shown) return <ProblemBanner class="msg-notice" error={invitation.error} onRetry={invitation.reload} />;
    const { event, method, canAnswer, isOutdated, conflicts, myAnswer } = shown;
    const note = method === 'cancel' ? calendar.cancelled : isOutdated ? calendar.outdated : undefined;
    return (
      <section class="invitation" aria-label={calendar.invitation}>
        <Icon name="calendar" />
        <div class="grow">
          <h2>{event.summary || calendar.noTitle}</h2>
          {note && <span class="tag tag-warn">{note}</span>}
          <EventFacts event={event} />
          {conflicts.length > 0 && (
            <p class="event-when">
              <Icon name="alert" size="sm" />
              <span>{calendar.conflicts(conflicts.map((title) => title || calendar.noTitle).join(', '))}</span>
            </p>
          )}
          {event.attendees.length > 0 && <AttendeeList attendees={event.attendees} organizer={event.organizer} />}
          <ProblemBanner error={answer.error} />
          <div class="button-row">
            {() =>
              canAnswer &&
              canAct() &&
              REPLIES.map((reply) => (
                <Button
                  size="sm"
                  kind={myAnswer === reply ? 'primary' : 'secondary'}
                  aria-pressed={myAnswer === reply}
                  disabled={answer.isBusy}
                  onClick={() => void answer.run(reply)}
                >
                  {calendar.replies[reply]}
                </Button>
              ))
            }
            <a class="btn btn-ghost btn-sm" href={`${CALENDAR_PATH}?date=${event.start.slice(0, 10)}`}>
              {calendar.open}
            </a>
          </div>
        </div>
      </section>
    );
  };
}
