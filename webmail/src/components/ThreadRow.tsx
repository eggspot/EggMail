import { Show, classes, derived, onEnd } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import type { Contact } from '../api/types';
import { useFormats, useText } from '../i18n';
import type { Texts } from '../i18n';
import { today } from '../lib/clock';
import { nameOf } from '../lib/people';
import type { Row } from '../state/rows';
import { LiveAvatar } from './Avatar';
import { IconButton } from './Button';
import { Highlighted } from './Highlighted';
import { Icon } from './Icon';
import { LabelTags } from './LabelTags';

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
  row: Live<Row>;
  href: Live<string>;
  words: Live<string[]>;
  folderTag: Live<string | null>;
  showsRecipients: Live<boolean>;
  isOpen: Live<boolean>;
  isChecked: Live<boolean>;
  isFocused: Live<boolean>;
  isSelecting: Live<boolean>;
  isAiDraft: Live<boolean>;
  dueAt: Live<string | undefined>;
  actions: Live<RowActions | null>;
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

function stateTags(row: Row, isExplainedDraft: boolean, isAiDraft: boolean, { list, approval }: Texts): Child {
  const isDraftList = row.latest.isDraft && row.key === row.latest.id;
  return [
    isAiDraft && (
      <span class="tag tag-ai">
        <Icon name="spark" size="sm" />
        {approval.tag}
      </span>
    ),
    row.hasDraft && !isDraftList && !isExplainedDraft && <span class="tag tag-bad">{list.draft}</span>,
    row.deliveryState === 'failed' && (
      <span class="tag tag-bad">
        <Icon name="alert" size="sm" />
        {list.failedToSend}
      </span>
    ),
    row.deliveryState === 'partly_delivered' && <span class="tag tag-warn">{list.partly}</span>,
    row.deliveryState === 'delayed' && (
      <span class="tag tag-warn">
        <Icon name="clock" size="sm" />
        {list.delayed}
      </span>
    ),
  ];
}

type RowPointerEvent = PointerEvent & { currentTarget: HTMLLIElement };

interface Press {
  x: number;
  y: number;
  isSwipe: boolean;
  timer: ReturnType<typeof setTimeout>;
}

function touches(onLongPress: () => void, onSwipe: Live<((side: 'left' | 'right') => void) | null>) {
  let press: Press | null = null;
  let isHandled = false;
  const forget = () => {
    if (press) clearTimeout(press.timer);
    press = null;
  };
  onEnd(forget);
  const end = (item: HTMLElement) => {
    forget();
    item.style.removeProperty('--swipe');
    delete item.dataset.swipe;
  };
  return {
    isHandled: () => {
      const wasHandled = isHandled;
      isHandled = false;
      return wasHandled;
    },
    onPointerDown: (event: RowPointerEvent) => {
      if (event.pointerType !== 'touch') return;
      isHandled = false;
      const timer = setTimeout(() => {
        press = null;
        isHandled = true;
        navigator.vibrate?.(10);
        onLongPress();
      }, LONG_PRESS_MS);
      press = { x: event.clientX, y: event.clientY, isSwipe: false, timer };
    },
    onPointerMove: (event: RowPointerEvent) => {
      if (!press) return;
      const [dx, dy] = [event.clientX - press.x, event.clientY - press.y];
      if (!press.isSwipe && Math.abs(dy) > MOVED_PX) return end(event.currentTarget);
      if (Math.abs(dx) <= MOVED_PX && !press.isSwipe) return;
      clearTimeout(press.timer);
      if (!onSwipe()) return;
      if (!press.isSwipe) event.currentTarget.setPointerCapture(event.pointerId);
      press.isSwipe = true;
      event.currentTarget.style.setProperty('--swipe', `${Math.round(dx)}px`);
      event.currentTarget.dataset.swipe = dx > 0 ? 'right' : 'left';
    },
    onPointerUp: (event: RowPointerEvent) => {
      const start = press;
      const dx = start ? event.clientX - start.x : 0;
      end(event.currentTarget);
      if (!start?.isSwipe) return;
      isHandled = true;
      if (Math.abs(dx) >= SWIPED_PX) onSwipe()?.(dx > 0 ? 'right' : 'left');
    },
    onPointerCancel: (event: RowPointerEvent) => end(event.currentTarget),
  };
}

export function ThreadRow(props: ThreadRowProps) {
  const { row, href, words, folderTag, showsRecipients, isOpen, isChecked, isFocused, isSelecting, isAiDraft, dueAt, actions } = props;
  const texts = useText();
  const formats = useFormats();
  const isUnread = derived(() => row().unseenCount > 0);
  const subject = derived(() => row().latest.subject?.trim() || texts.list.noSubject);
  const people = derived(() => peopleText(row(), showsRecipients(), texts));
  const time = derived(() => {
    today();
    return formats.listTime(row().latestAt);
  });
  const swipe = () => {
    const possible = actions();
    if (!possible) return null;
    return (side: 'left' | 'right') => {
      if (side === 'left') possible.delete(row());
      else possible.archive?.(row());
    };
  };
  const { isHandled, ...touch } = touches(() => props.onToggle(row(), false), swipe);
  const looks = classes(
    'thread',
    () => isUnread() && 'is-unread',
    () => isOpen() && 'is-open',
    () => isChecked() && 'is-checked',
    () => isFocused() && 'is-focused',
    () => row().deliveryState === 'failed' && 'is-failed',
  );
  const open = (event: MouseEvent) => {
    if (isHandled()) return event.preventDefault();
    if (event.ctrlKey || event.metaKey || event.button) return;
    if (event.shiftKey || (isSelecting() && window.matchMedia?.('(pointer: coarse)').matches)) {
      event.preventDefault();
      return props.onToggle(row(), event.shiftKey);
    }
    props.onOpen(row(), event);
  };
  return (
    <li
      class={looks}
      data-key={row().key}
      {...touch}
      onContextMenu={(event) => {
        if (event.pointerType === 'touch') event.preventDefault();
      }}
    >
      <a
        class="thread-link"
        href={href}
        aria-current={() => (isOpen() ? 'true' : undefined)}
        aria-label={() => [isUnread() && texts.list.unread, people(), subject(), time()].filter(Boolean).join(', ')}
        onClick={open}
      />
      <label class="thread-lead" onClick={(event) => event.stopPropagation()}>
        <LiveAvatar person={() => personShown(row(), showsRecipients())} />
        <input
          type="checkbox"
          checked={isChecked}
          aria-label={texts.list.select}
          onClick={(event) => props.onToggle(row(), event.shiftKey)}
        />
      </label>
      <div class="thread-top">
        <span class="thread-from">
          <Highlighted text={people} words={words} />
        </span>
        {() => row().messageCount > 1 && <span class="thread-count">{row().messageCount}</span>}
        <time class="thread-time" dateTime={() => row().latestAt} title={() => formats.fullTime(row().latestAt)}>
          {time}
        </time>
      </div>
      <div class="thread-subject">
        {() => folderTag() && <span class="tag">{folderTag()}</span>}
        {() => {
          const at = dueAt();
          return (
            at && (
              <span class="tag tag-info">
                <Icon name="clock" size="sm" />
                {formats.moment(at)}
              </span>
            )
          );
        }}
        {() => stateTags(row(), isAiDraft() || dueAt() !== undefined, isAiDraft(), texts)}
        <LabelTags mailboxId={() => row().mailboxId} keywords={() => row().keywords} />
        <span>
          <Highlighted text={subject} words={words} />
        </span>
      </div>
      <div class="thread-bottom">
        <span class="thread-snippet">
          <Highlighted text={() => row().latest.snippet} words={words} />
        </span>
        <span class="thread-marks">
          {() => row().hasAttachment && <Icon name="clip" size="sm" />}
          {() =>
            row().isFlagged && (
              <span class="is-flagged">
                <Icon name="star" size="sm" isFilled />
              </span>
            )
          }
        </span>
      </div>
      <Show when={actions}>{(possible) => <QuickActions row={row} isUnread={isUnread} actions={possible} />}</Show>
    </li>
  );
}

function QuickActions({ row, isUnread, actions }: { row: Live<Row>; isUnread: Live<boolean>; actions: Live<RowActions> }) {
  const { actions: words } = useText();
  const isFlagged = derived(() => row().isFlagged);
  const isArchivable = derived(() => actions().archive !== undefined);
  return (
    <>
      <div class="thread-actions">
        <Show when={isArchivable}>
          {() => <IconButton icon="archive" label={words.archive} tabIndex={-1} onClick={() => actions().archive?.(row())} />}
        </Show>
        <IconButton icon="trash" label={words.delete} tabIndex={-1} onClick={() => actions().delete(row())} />
        <IconButton
          icon={() => (isUnread() ? 'mail-open' : 'mail')}
          label={() => (isUnread() ? words.read : words.unread)}
          tabIndex={-1}
          onClick={() => actions().toggleSeen(row())}
        />
        <IconButton
          icon="star"
          label={() => (isFlagged() ? words.unflag : words.flag)}
          class={() => (isFlagged() ? 'is-flagged' : undefined)}
          isFilled={isFlagged}
          tabIndex={-1}
          onClick={() => actions().toggleFlag(row())}
        />
      </div>
      <Show when={isArchivable}>
        {() => (
          <span class="swipe-hint swipe-hint-right" aria-hidden="true">
            <Icon name="archive" />
          </span>
        )}
      </Show>
      <span class="swipe-hint swipe-hint-left" aria-hidden="true">
        <Icon name="trash" />
      </span>
    </>
  );
}

export function ListSection({ children }: { children: Child }) {
  return <li class="list-section">{children}</li>;
}
