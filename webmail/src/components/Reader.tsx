import { Each, Show, classes, createRef, derived, effect, onEnd, onShown, state, untracked } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import type { Folder, Mailbox, Message, MessageSummary } from '../api/types';
import { useText } from '../i18n';
import { hasStatus } from '../lib/errors';
import { observed } from '../lib/observable';
import { useApp, useShortcuts } from '../state/app';
import type { AnswerMode } from '../state/drafting';
import { rowOfMessages } from '../state/rows';
import type { Row } from '../state/rows';
import { ApprovalCard } from './ApprovalCard';
import { ProblemBanner } from './Banner';
import { Button, IconButton } from './Button';
import { folderName } from './FolderIcon';
import { Icon } from './Icon';
import { LabelPicker } from './LabelPicker';
import { LabelTags } from './LabelTags';
import { LaterMenu } from './LaterMenu';
import { Menu, MenuItem } from './Menu';
import { DraftCard, MessageCard } from './MessageCard';
import type { MessageActions } from './MessageCard';
import { MovePicker } from './MovePicker';
import { LoadingLines, Placeholder } from './Placeholder';
import { canWrite } from './Rail';

const MOST_SHOWN_COLLAPSED = 4;
const BEFORE_PRINTING_MS = 300;
const NO_MESSAGES: MessageSummary[] = [];

export interface Neighbors {
  newer: Row | null;
  older: Row | null;
  position: number;
  count: string;
}

interface ReaderProps {
  mailbox: Live<Mailbox>;
  threadId: string;
  folder: Live<Folder | null>;
  row: Live<Row | null>;
  neighbors: Live<Neighbors | null>;
  onOpen: (row: Row) => void;
  onBack: () => void;
  onLeft: (next: Row | null) => void;
}

function rowOfThread(mailboxId: string, threadId: string, messages: MessageSummary[], folder: Folder | null): Row | null {
  const latestFirst = messages.toReversed();
  const folderId = latestFirst.find((message) => message.folderId === folder?.id)?.folderId ?? latestFirst[0]?.folderId;
  const [latest, ...others] = latestFirst.filter((message) => message.folderId === folderId);
  return latest ? rowOfMessages(mailboxId, [latest, ...others], `${latest.folderId}/${threadId}`) : null;
}

export function Reader(props: ReaderProps) {
  const { mailbox, threadId, folder, neighbors, onOpen, onBack, onLeft } = props;
  const { store, composing, organizing, timers } = useApp();
  const texts = useText();
  const id = derived(() => mailbox().id);
  const role = derived(() => folder()?.role ?? null);
  const discardedFolderId = derived(() => (role() === 'trash' || role() === 'spam' ? folder()?.id : undefined));
  const thread = observed(store, () => store.thread(id(), threadId));
  const messages = derived(() => thread().messages ?? NO_MESSAGES);
  const isLoaded = derived(() => thread().messages !== null);
  const row = derived(() => props.row() ?? rowOfThread(id(), threadId, messages(), folder()));
  const rowKey = derived(() => row()?.key);
  const canEdit = derived(() => canWrite(mailbox()));
  const approvals = observed(store, () => store.approvals(id()) ?? []);
  const isWaiting = derived(() => approvals().some((approval) => messages().some((message) => message.id === approval.draftId)));
  const [moveRequest, labelRequest, snoozeRequest] = [state(0), state(0), state(0)];
  const canSnooze = derived(() => role() !== 'scheduled' && !discardedFolderId());
  const expansion = expansionOf(messages);
  const scroller = createRef<HTMLDivElement>();
  const load = () => void store.loadThread(id(), threadId, discardedFolderId());

  effect(load);
  effect(() => store.setOpenRow(rowKey() ?? `/${threadId}`));
  onEnd(() => store.setOpenRow(null));

  const noticed = new Set<string>();
  const markSeen = () => {
    const shown = row();
    if (!shown) return;
    const isNew = ({ id: messageId, isSeen, folderId }: MessageSummary) =>
      !isSeen && folderId === shown.folderId && !noticed.has(messageId);
    const hasNew = messages().some(isNew);
    for (const message of messages()) noticed.add(message.id);
    if (hasNew) store.editRows([shown], { isSeen: true });
  };
  effect(() => {
    messages();
    rowKey();
    if (canEdit()) untracked(markSeen);
  });

  effect(() => {
    if (!isLoaded()) return;
    onShown(() => {
      const cards = scroller.current?.querySelectorAll('.msg:not(.is-collapsed), .ai-draft') ?? [];
      if (messages().length > 1) cards[0]?.scrollIntoView?.({ block: 'start' });
    });
  });

  const rows = () => {
    const shown = row();
    return shown ? [shown] : [];
  };
  const nextToRead = () => neighbors()?.older ?? neighbors()?.newer ?? null;
  const leaveAfter = async (act: () => boolean | Promise<boolean>) => {
    const next = nextToRead();
    if (await act()) onLeft(next);
  };
  const archive = () => void leaveAfter(() => organizing.archive(rows()));
  const remove = () => void leaveAfter(() => organizing.delete(rows()));
  const reportSpam = () => void leaveAfter(() => organizing.reportSpam(rows()));
  const markUnread = () => {
    organizing.change(rows(), { isSeen: false });
    onBack();
  };
  const snooze = (until: Date) => void leaveAfter(() => organizing.snooze(rows(), until));
  const toggleFlag = () => organizing.change(rows(), { isFlagged: !row()?.isFlagged });

  const last = derived(() => messages().findLast((message) => !message.isDraft));
  const answerLast = async (mode: AnswerMode) => {
    const summary = last();
    if (!summary) return;
    const owner = mailbox();
    const message = store.message(summary.id).message ?? (await store.loadMessage(owner.id, summary.id));
    if (message) void composing.startAnswer(owner, message, mode);
  };
  useShortcuts(
    {
      back: onBack,
      archive,
      delete: remove,
      unread: markUnread,
      flag: toggleFlag,
      move: () => moveRequest.update((count) => count + 1),
      label: () => labelRequest.update((count) => count + 1),
      snooze: () => canSnooze() && snoozeRequest.update((count) => count + 1),
      reply: () => void answerLast('reply'),
      replyAll: () => void answerLast('reply_all'),
      forward: () => void answerLast('forward'),
    },
    canEdit,
  );
  useShortcuts({ back: onBack }, () => !canEdit());

  const compose = (link: string) => void composing.startFromLink(mailbox(), link);
  const markUnreadFrom = (message: MessageSummary) => {
    const all = messages();
    const later = all.slice(all.findIndex((each) => each.id === message.id)).filter((each) => each.folderId === row()?.folderId);
    store.editMessages(id(), later.length ? later : [message], { isSeen: false });
    onBack();
  };
  const messageActions = derived((): MessageActions | null =>
    canEdit()
      ? {
          answer: (message: Message, mode) => void composing.startAnswer(mailbox(), message, mode),
          sendAgain: (message: Message) => void composing.startAgain(mailbox(), message),
          markUnreadFrom,
          delete: discardedFolderId() ? null : (message) => organizing.deleteMessage(id(), message),
          block: (message) => void organizing.block(id(), message),
          addContact: (person) => void organizing.addContact(person),
        }
      : null,
  );
  const isInSpam = derived(() => role() === 'spam');
  const isOnly = derived(() => messages().length === 1);
  const problem = derived(() => (thread().messages ? undefined : thread().error));

  const drawMessage = (message: Live<MessageSummary>, index: Live<number>) => {
    const approval = derived(() => approvals().find((each) => each.draftId === message().id));
    const kind = derived(() => (approval() ? 'approval' : message().isDraft ? 'draft' : 'message'));
    return () => {
      const waiting = untracked(approval);
      if (kind() === 'approval' && waiting) {
        return (
          <ApprovalCard
            mailbox={mailbox()}
            approval={waiting}
            summary={message}
            canDecide={canEdit}
            onDecided={() => isOnly() && onLeft(nextToRead())}
            compose={compose}
          />
        );
      }
      if (kind() === 'draft') {
        return (
          <DraftCard
            summary={message}
            sendsAt={observed(timers, () => timers.of(id()).find((timer) => timer.messageId === message().id)?.dueAt)}
            canOpen={canEdit}
            onOpen={() => void composing.openDraft(mailbox(), message().id)}
            onStop={() => void composing.stopSending(id(), message().id)}
          />
        );
      }
      return (
        <>
          {() =>
            index() === 1 &&
            expansion.hiddenCount() > 0 && (
              <button type="button" class="older-messages" onClick={expansion.showAll}>
                {texts.reader.olderMessages(expansion.hiddenCount())}
              </button>
            )
          }
          <MessageCard
            mailbox={mailbox}
            summary={message}
            isExpanded={derived(() => expansion.isExpanded(message()))}
            isOnly={isOnly}
            isInSpam={isInSpam}
            actions={messageActions}
            onToggle={() => expansion.toggle(message())}
            compose={compose}
          />
        </>
      );
    };
  };

  const editableRow = derived<Row | null | undefined>(() => (canEdit() ? row() : null));

  const page = () => (
    <main class="reader" aria-busy={() => !isLoaded()}>
      <div class={classes('reader-bar', () => !isLoaded() && 'is-loading')} role="toolbar" aria-label={texts.actions.label}>
        <IconButton class="only-phone" icon="back" label={texts.actions.back} onClick={onBack} />
        <Show when={editableRow}>
          {(shown) => (
            <>
              {() =>
                role() === 'archive' || role() === 'snoozed' || discardedFolderId() ? (
                  <IconButton
                    icon="inbox"
                    label={isInSpam() ? texts.actions.notSpam : texts.actions.moveToInbox}
                    onClick={() => void leaveAfter(() => organizing.moveToInbox(rows()))}
                  />
                ) : (
                  <IconButton icon="archive" label={texts.actions.archive} onClick={archive} />
                )
              }
              {() => !isInSpam() && <IconButton class="only-desktop" icon="spam" label={texts.actions.spam} onClick={reportSpam} />}
              <IconButton
                icon="trash"
                label={() => (discardedFolderId() ? texts.actions.deleteForever : texts.actions.delete)}
                onClick={remove}
              />
              <span class="divider-v only-desktop" />
              <IconButton icon="mail" label={texts.actions.unread} onClick={markUnread} />
              <MovePicker
                mailboxId={id}
                currentFolderId={() => shown().folderId}
                openRequest={moveRequest}
                onChoose={(chosen) => void leaveAfter(() => organizing.move(rows(), chosen))}
              />
              <LabelPicker mailboxId={id} rows={rows} openRequest={labelRequest} />
              <Show when={canSnooze}>
                {() => (
                  <LaterMenu
                    label={texts.later.snooze}
                    openRequest={snoozeRequest}
                    trigger={(props) => <IconButton icon="clock" label={texts.later.snooze} {...props} />}
                    onChoose={snooze}
                  />
                )}
              </Show>
              <IconButton
                icon="star"
                label={() => (shown().isFlagged ? texts.actions.unflag : texts.actions.flag)}
                class={() => (shown().isFlagged ? 'is-flagged' : undefined)}
                isFilled={() => shown().isFlagged}
                aria-pressed={() => shown().isFlagged}
                onClick={toggleFlag}
              />
            </>
          )}
        </Show>
        <Menu
          label={texts.actions.more}
          align="end"
          trigger={(trigger) => <IconButton icon="more" label={texts.actions.more} {...trigger} />}
        >
          {(close) => (
            <>
              {canEdit() && !isInSpam() && (
                <MenuItem
                  icon="spam"
                  label={texts.actions.spam}
                  onChoose={() => {
                    close();
                    reportSpam();
                  }}
                />
              )}
              <MenuItem
                icon="file"
                label={texts.actions.print}
                onChoose={() => {
                  close();
                  expansion.expandAll();
                  setTimeout(() => window.print(), BEFORE_PRINTING_MS);
                }}
              />
            </>
          )}
        </Menu>
        <Show when={neighbors}>{(around) => <NeighborButtons neighbors={around} onOpen={onOpen} />}</Show>
      </div>
      <div class="reader-scroll" ref={scroller}>
        <article class="conv">
          <header class="conv-head">
            <div class="grow">
              <h1>
                {() =>
                  (messages()[0] ?? row()?.latest)?.subject?.trim() || (isLoaded() || row() ? texts.list.noSubject : '')
                }
              </h1>
              <Tags mailboxId={id} messages={messages} keywords={() => row()?.keywords ?? []} isWaiting={isWaiting} />
            </div>
          </header>
          {() =>
            !isLoaded() && (
              <section class="msg">
                <div class="mail-body">
                  <LoadingLines />
                </div>
              </section>
            )
          }
          <Each of={expansion.shown} by={(message) => message.id}>
            {drawMessage}
          </Each>
          <Show when={derived(() => canEdit() && last() !== undefined)}>
            {() => (
              <div class={classes('reply-actions', () => isWaiting() && 'only-desktop')}>
                <Button icon="reply" onClick={() => void answerLast('reply')}>
                  {texts.reader.reply}
                </Button>
                <Button icon="reply-all" onClick={() => void answerLast('reply_all')}>
                  {texts.reader.replyAll}
                </Button>
                <Button icon="forward" onClick={() => void answerLast('forward')}>
                  {texts.reader.forward}
                </Button>
              </div>
            )}
          </Show>
        </article>
      </div>
    </main>
  );

  return () => (problem() === undefined ? untracked(page) : <NotOpened problem={problem} onBack={onBack} onRetry={load} />);
}

function NeighborButtons({ neighbors, onOpen }: { neighbors: Live<Neighbors>; onOpen: (row: Row) => void }) {
  const { actions } = useText();
  const openNext = (side: 'newer' | 'older') => {
    const next = neighbors()[side];
    if (next) onOpen(next);
  };
  return (
    <div class="reader-bar-end only-desktop">
      <span>{() => actions.position(neighbors().position, neighbors().count)}</span>
      <IconButton
        icon="chevron-left"
        label={actions.newer}
        disabled={() => !neighbors().newer}
        onClick={() => openNext('newer')}
      />
      <IconButton
        icon="chevron-right"
        label={actions.older}
        disabled={() => !neighbors().older}
        onClick={() => openNext('older')}
      />
    </div>
  );
}

function Tags({ mailboxId, messages, keywords, isWaiting }: {
  mailboxId: Live<string>;
  messages: Live<MessageSummary[]>;
  keywords: Live<string[]>;
  isWaiting: Live<boolean>;
}) {
  const { store } = useApp();
  const texts = useText();
  const isUsed = (folder: Folder) => messages().some((message) => message.folderId === folder.id && !message.isDraft);
  const folders = observed(store, () => (store.folders(mailboxId()) ?? []).filter(isUsed));
  return (
    <div class="conv-tags">
      <Each of={folders} by={(folder) => folder.id}>
        {(folder) => <span class={`tag${folder().role ? '' : ' tag-accent'}`}>{() => folderName(folder(), texts)}</span>}
      </Each>
      <LabelTags mailboxId={mailboxId} keywords={keywords} />
      {() =>
        isWaiting() && (
          <span class="tag tag-ai">
            <Icon name="spark" size="sm" />
            {texts.approval.waiting}
          </span>
        )
      }
    </div>
  );
}

function NotOpened({ problem, onBack, onRetry }: { problem: Live<unknown>; onBack: () => void; onRetry: () => void }) {
  const texts = useText();
  return (
    <main class="reader">
      <div class="reader-bar only-phone">
        <IconButton icon="back" label={texts.actions.back} onClick={onBack} />
      </div>
      {() =>
        hasStatus(problem(), 404) ? (
          <Placeholder icon="mail" title={texts.reader.gone} text={texts.reader.goneText} />
        ) : (
          <ProblemBanner class="reader-problem" error={problem} onRetry={onRetry} />
        )
      }
    </main>
  );
}

function missedSomebody({ deliveryState }: MessageSummary): boolean {
  return deliveryState === 'failed' || deliveryState === 'partly_delivered';
}

function expansionOf(messages: Live<MessageSummary[]>) {
  const chosen = state<ReadonlyMap<string, boolean>>(new Map());
  const showsAll = state(false);
  const wasUnread = new Map<string, boolean>();
  const isNew = ({ id, isSeen }: MessageSummary): boolean => {
    const known = wasUnread.get(id) ?? !isSeen;
    wasUnread.set(id, known);
    return known;
  };
  effect(() => messages().forEach(isNew));
  const lastId = derived(() => messages().findLast((message) => !message.isDraft)?.id);
  const isExpanded = (message: MessageSummary) =>
    chosen().get(message.id) ?? (message.id === lastId() || isNew(message) || missedSomebody(message));
  const hiddenEnd = derived(() => {
    const firstOpen = messages().findIndex((message) => message.isDraft || isExpanded(message));
    return showsAll() || firstOpen <= MOST_SHOWN_COLLAPSED ? 1 : firstOpen - 1;
  });
  return {
    isExpanded,
    toggle: (message: MessageSummary) => chosen.update((map) => new Map(map).set(message.id, !isExpanded(message))),
    showAll: () => showsAll.set(true),
    expandAll: () => {
      showsAll.set(true);
      chosen.set(new Map(messages().map((message) => [message.id, true])));
    },
    shown: derived(() => (hiddenEnd() > 1 ? [...messages().slice(0, 1), ...messages().slice(hiddenEnd())] : messages())),
    hiddenCount: derived(() => hiddenEnd() - 1),
  };
}
