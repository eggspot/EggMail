import type { ComponentChildren, JSX } from 'preact';
import { useRef } from 'preact/hooks';
import type { Contact } from '../api/types';
import { useFormats, useText } from '../i18n';
import type { Texts } from '../i18n';
import { nameOf } from '../lib/people';
import type { Row } from '../state/rows';
import { Avatar } from './Avatar';
import { IconButton } from './Button';
import { Highlighted } from './Highlighted';
import { Icon } from './Icon';

const LONG_PRESS_MS = 450;
const MOVED_PX = 10;
const SWIPED_PX = 88;

export interface RowActions {
  archive?: (row: Row) => void;
  delete: (row: Row) => void;
  toggleSeen: (row: Row) => void;
  toggleFlag: (row: Row) => void;
}

interface ThreadRowProps {
  row: Row;
  href: string;
  words: string[];
  folderTag: string | null;
  showsRecipients: boolean;
  isOpen: boolean;
  isChecked: boolean;
  isFocused: boolean;
  isSelecting: boolean;
  isAiDraft: boolean;
  actions: RowActions | null;
  onOpen: (row: Row, event: MouseEvent) => void;
  onToggle: (row: Row, isRange: boolean) => void;
}

export function peopleText(row: Row, showsRecipients: boolean, texts: Texts): string {
  if (showsRecipients) return row.recipients.length ? texts.list.to(row.recipients.map(nameOf).join(', ')) : texts.list.draft;
  if (!row.participants.length) return texts.list.unknownSender;
  return row.participants.map((person) => (person.isMe ? texts.me : nameOf(person))).join(', ');
}

function personShown(row: Row, showsRecipients: boolean): Contact | null {
  if (showsRecipients) return row.recipients[0] ?? row.latest.from;
  return row.participants.findLast((person) => !person.isMe) ?? row.participants[0] ?? row.latest.from;
}

function StateTags({ row, texts, isDraftList, isAiDraft }: { row: Row; texts: Texts; isDraftList: boolean; isAiDraft: boolean }) {
  const { list, approval } = texts;
  return (
    <>
      {isAiDraft && (
        <span class="tag tag-ai">
          <Icon name="spark" size="sm" />
          {approval.tag}
        </span>
      )}
      {row.hasDraft && !isDraftList && !isAiDraft && <span class="tag tag-bad">{list.draft}</span>}
      {row.deliveryState === 'failed' && (
        <span class="tag tag-bad">
          <Icon name="alert" size="sm" />
          {list.failedToSend}
        </span>
      )}
      {row.deliveryState === 'partly_delivered' && <span class="tag tag-warn">{list.partly}</span>}
      {row.deliveryState === 'delayed' && (
        <span class="tag tag-warn">
          <Icon name="clock" size="sm" />
          {list.delayed}
        </span>
      )}
    </>
  );
}

interface Press {
  x: number;
  y: number;
  isSwipe: boolean;
  timer: ReturnType<typeof setTimeout>;
}

function useTouch(onLongPress: () => void, onSwipe: ((side: 'left' | 'right') => void) | null) {
  const press = useRef<Press | null>(null);
  const isHandled = useRef(false);
  const end = (item: HTMLElement) => {
    if (press.current) clearTimeout(press.current.timer);
    press.current = null;
    item.style.removeProperty('--swipe');
    delete item.dataset.swipe;
  };
  return {
    isHandled: () => {
      const wasHandled = isHandled.current;
      isHandled.current = false;
      return wasHandled;
    },
    onPointerDown: (event: JSX.TargetedPointerEvent<HTMLLIElement>) => {
      if (event.pointerType !== 'touch') return;
      isHandled.current = false;
      const timer = setTimeout(() => {
        press.current = null;
        isHandled.current = true;
        navigator.vibrate?.(10);
        onLongPress();
      }, LONG_PRESS_MS);
      press.current = { x: event.clientX, y: event.clientY, isSwipe: false, timer };
    },
    onPointerMove: (event: JSX.TargetedPointerEvent<HTMLLIElement>) => {
      const start = press.current;
      if (!start) return;
      const [dx, dy] = [event.clientX - start.x, event.clientY - start.y];
      if (!start.isSwipe && Math.abs(dy) > MOVED_PX) return end(event.currentTarget);
      if (Math.abs(dx) <= MOVED_PX && !start.isSwipe) return;
      clearTimeout(start.timer);
      if (!onSwipe) return;
      if (!start.isSwipe) event.currentTarget.setPointerCapture(event.pointerId);
      start.isSwipe = true;
      event.currentTarget.style.setProperty('--swipe', `${Math.round(dx)}px`);
      event.currentTarget.dataset.swipe = dx > 0 ? 'right' : 'left';
    },
    onPointerUp: (event: JSX.TargetedPointerEvent<HTMLLIElement>) => {
      const start = press.current;
      const dx = start ? event.clientX - start.x : 0;
      end(event.currentTarget);
      if (!start?.isSwipe) return;
      isHandled.current = true;
      if (Math.abs(dx) >= SWIPED_PX) onSwipe?.(dx > 0 ? 'right' : 'left');
    },
    onPointerCancel: (event: JSX.TargetedPointerEvent<HTMLLIElement>) => end(event.currentTarget),
  };
}

export function ThreadRow(props: ThreadRowProps) {
  const { row, href, words, folderTag, showsRecipients, isOpen, isChecked, isFocused, isSelecting, isAiDraft, actions } = props;
  const texts = useText();
  const formats = useFormats();
  const isUnread = row.unseenCount > 0;
  const subject = row.latest.subject?.trim() || texts.list.noSubject;
  const people = peopleText(row, showsRecipients, texts);
  const time = formats.listTime(row.latestAt);
  const swipe = actions
    ? (side: 'left' | 'right') => {
        if (side === 'left') actions.delete(row);
        else actions.archive?.(row);
      }
    : null;
  const { isHandled, ...touch } = useTouch(() => props.onToggle(row, false), swipe);
  const classes = [
    'thread',
    isUnread && 'is-unread',
    isOpen && 'is-open',
    isChecked && 'is-checked',
    isFocused && 'is-focused',
    row.deliveryState === 'failed' && 'is-failed',
  ];
  return (
    <li
      class={classes.filter(Boolean).join(' ')}
      data-key={row.key}
      {...touch}
      onContextMenu={(event) => {
        if ((event as unknown as PointerEvent).pointerType === 'touch') event.preventDefault();
      }}
    >
      <a
        class="thread-link"
        href={href}
        aria-current={isOpen ? 'true' : undefined}
        aria-label={[isUnread && texts.list.unread, people, subject, time].filter(Boolean).join(', ')}
        onClick={(event) => {
          if (isHandled()) return event.preventDefault();
          if (event.ctrlKey || event.metaKey || event.button) return;
          if (event.shiftKey || (isSelecting && window.matchMedia?.('(pointer: coarse)').matches)) {
            event.preventDefault();
            return props.onToggle(row, event.shiftKey);
          }
          props.onOpen(row, event);
        }}
      />
      <label class="thread-lead" onClick={(event) => event.stopPropagation()}>
        <Avatar person={personShown(row, showsRecipients)} />
        <input
          type="checkbox"
          checked={isChecked}
          aria-label={texts.list.select}
          onClick={(event) => props.onToggle(row, event.shiftKey)}
        />
      </label>
      <div class="thread-top">
        <span class="thread-from">
          <Highlighted text={people} words={words} />
        </span>
        {row.messageCount > 1 && <span class="thread-count">{row.messageCount}</span>}
        <time class="thread-time" dateTime={row.latestAt} title={formats.fullTime(row.latestAt)}>
          {time}
        </time>
      </div>
      <div class="thread-subject">
        {folderTag && <span class="tag">{folderTag}</span>}
        <StateTags row={row} texts={texts} isDraftList={row.latest.isDraft && row.key === row.latest.id} isAiDraft={isAiDraft} />
        <span>
          <Highlighted text={subject} words={words} />
        </span>
      </div>
      <div class="thread-bottom">
        <span class="thread-snippet">
          <Highlighted text={row.latest.snippet} words={words} />
        </span>
        <span class="thread-marks">
          {row.hasAttachment && <Icon name="clip" size="sm" />}
          {row.isFlagged && (
            <span class="is-flagged">
              <Icon name="star" size="sm" isFilled />
            </span>
          )}
        </span>
      </div>
      {actions && <QuickActions row={row} actions={actions} />}
      {actions && <SwipeHint archives={!!actions.archive} />}
    </li>
  );
}

function QuickActions({ row, actions }: { row: Row; actions: RowActions }) {
  const { actions: words } = useText();
  const isUnread = row.unseenCount > 0;
  return (
    <div class="thread-actions">
      {actions.archive && (
        <IconButton icon="archive" label={words.archive} tabIndex={-1} onClick={() => actions.archive?.(row)} />
      )}
      <IconButton icon="trash" label={words.delete} tabIndex={-1} onClick={() => actions.delete(row)} />
      <IconButton
        icon={isUnread ? 'mail-open' : 'mail'}
        label={isUnread ? words.read : words.unread}
        tabIndex={-1}
        onClick={() => actions.toggleSeen(row)}
      />
      <IconButton
        icon="star"
        label={row.isFlagged ? words.unflag : words.flag}
        class={row.isFlagged ? 'is-flagged' : undefined}
        isFilled={row.isFlagged}
        tabIndex={-1}
        onClick={() => actions.toggleFlag(row)}
      />
    </div>
  );
}

function SwipeHint({ archives }: { archives: boolean }) {
  return (
    <>
      {archives && (
        <span class="swipe-hint swipe-hint-right" aria-hidden="true">
          <Icon name="archive" />
        </span>
      )}
      <span class="swipe-hint swipe-hint-left" aria-hidden="true">
        <Icon name="trash" />
      </span>
    </>
  );
}

export function ListSection({ children }: { children: ComponentChildren }) {
  return <li class="list-section">{children}</li>;
}
