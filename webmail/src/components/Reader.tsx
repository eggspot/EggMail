import { Fragment } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import type { Folder, Mailbox, Message, MessageSummary } from '../api/types';
import { useText } from '../i18n';
import { hasStatus } from '../lib/errors';
import { useVersion } from '../lib/observable';
import { useApp, useShortcuts } from '../state/app';
import type { AnswerMode } from '../state/drafting';
import { rowOfMessages } from '../state/rows';
import type { Row } from '../state/rows';
import { ApprovalCard } from './ApprovalCard';
import { ProblemBanner } from './Banner';
import { Button, IconButton } from './Button';
import { folderName } from './FolderIcon';
import { Icon } from './Icon';
import { Menu, MenuItem } from './Menu';
import { DraftCard, MessageCard } from './MessageCard';
import type { MessageActions } from './MessageCard';
import { MovePicker } from './MovePicker';
import { LoadingLines, Placeholder } from './Placeholder';
import { canWrite } from './Rail';

const MOST_SHOWN_COLLAPSED = 4;

export interface Neighbors {
  newer: Row | null;
  older: Row | null;
  position: number;
  count: string;
}

interface ReaderProps {
  mailbox: Mailbox;
  threadId: string;
  folder: Folder | null;
  row: Row | null;
  neighbors: Neighbors | null;
  onOpen: (row: Row) => void;
  onBack: () => void;
  onLeft: () => void;
}

function rowOfThread(mailboxId: string, threadId: string, messages: MessageSummary[], folder: Folder | null): Row | null {
  const latestFirst = messages.toReversed();
  const folderId = latestFirst.find((message) => message.folderId === folder?.id)?.folderId ?? latestFirst[0]?.folderId;
  const [latest, ...others] = latestFirst.filter((message) => message.folderId === folderId);
  return latest ? rowOfMessages(mailboxId, [latest, ...others], `${latest.folderId}/${threadId}`) : null;
}

export function Reader(props: ReaderProps) {
  const { mailbox, threadId, folder, neighbors, onOpen, onBack, onLeft } = props;
  const { store, composing, organizing } = useApp();
  const texts = useText();
  useVersion(store);
  const discardedFolderId = folder?.role === 'trash' || folder?.role === 'spam' ? folder.id : undefined;
  const thread = store.thread(mailbox.id, threadId);
  const messages = thread.messages ?? [];
  const row = props.row ?? rowOfThread(mailbox.id, threadId, messages, folder);
  const canEdit = canWrite(mailbox);
  const approvals = store.approvals(mailbox.id) ?? [];
  const isWaiting = approvals.some((approval) => messages.some(({ id }) => id === approval.draftId));
  const [moveRequest, setMoveRequest] = useState(0);
  const expansion = useExpansion(messages);
  const scroller = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void store.loadThread(mailbox.id, threadId, discardedFolderId);
  }, [store, mailbox.id, threadId, discardedFolderId]);

  useEffect(() => {
    store.setOpenRow(row?.key ?? `/${threadId}`);
    return () => store.setOpenRow(null);
  }, [store, row?.key, threadId]);

  const isLoaded = thread.messages !== null;
  const noticed = useRef(new Set<string>());
  useEffect(() => {
    if (!row || !canEdit) return;
    const isNew = ({ id, isSeen, folderId }: MessageSummary) => !isSeen && folderId === row.folderId && !noticed.current.has(id);
    const hasNew = messages.some(isNew);
    for (const { id } of messages) noticed.current.add(id);
    if (hasNew) store.editRows([row], { isSeen: true });
  }, [thread.messages, row?.key, canEdit]);

  const unreadFrom = useRef<string | null>(null);
  useEffect(() => {
    if (!isLoaded || unreadFrom.current === threadId) return;
    unreadFrom.current = threadId;
    const cards = scroller.current?.querySelectorAll('.msg:not(.is-collapsed), .ai-draft') ?? [];
    if (messages.length > 1) cards[0]?.scrollIntoView?.({ block: 'start' });
  }, [isLoaded, threadId]);

  const leaveAfter = (isDone: boolean) => {
    if (isDone) onLeft();
  };
  const rows = row ? [row] : [];
  const archive = () => leaveAfter(organizing.archive(rows));
  const remove = () => void organizing.delete(rows).then(leaveAfter);
  const markUnread = () => {
    organizing.change(rows, { isSeen: false });
    onBack();
  };
  const toggleFlag = () => row && organizing.change(rows, { isFlagged: !row.isFlagged });

  const written = messages.filter((message) => !message.isDraft);
  const last = written.at(-1);
  const answerLast = async (mode: AnswerMode) => {
    if (!last) return;
    const message = store.message(last.id).message ?? (await store.loadMessage(mailbox.id, last.id));
    if (message) void composing.startAnswer(mailbox, message, mode);
  };
  const isInArchive = folder?.role === 'archive';
  useShortcuts(
    {
      back: onBack,
      archive,
      delete: remove,
      unread: markUnread,
      flag: toggleFlag,
      move: () => setMoveRequest((count) => count + 1),
      reply: () => void answerLast('reply'),
      replyAll: () => void answerLast('reply_all'),
      forward: () => void answerLast('forward'),
    },
    canEdit,
  );
  useShortcuts({ back: onBack }, !canEdit);

  if (thread.error !== undefined && !thread.messages) {
    const isGone = hasStatus(thread.error, 404);
    return (
      <main class="reader">
        <div class="reader-bar only-phone">
          <IconButton icon="back" label={texts.actions.back} onClick={onBack} />
        </div>
        {isGone ? (
          <Placeholder icon="mail" title={texts.reader.gone} text={texts.reader.goneText} />
        ) : (
          <ProblemBanner
            class="reader-problem"
            error={thread.error}
            onRetry={() => void store.loadThread(mailbox.id, threadId, discardedFolderId)}
          />
        )}
      </main>
    );
  }

  const inFolder = (message: MessageSummary) => message.folderId === row?.folderId;
  const compose = (link: string) => void composing.startFromLink(mailbox, link);
  const messageActions: MessageActions | null = canEdit
    ? {
        answer: (message: Message, mode) => void composing.startAnswer(mailbox, message, mode),
        sendAgain: (message: Message) => void composing.startAgain(mailbox, message),
        markUnreadFrom: (message) => {
          const later = messages.slice(messages.findIndex(({ id }) => id === message.id)).filter(inFolder);
          store.editMessages(mailbox.id, later.length ? later : [message], { isSeen: false });
          onBack();
        },
        delete: discardedFolderId ? null : (message) => organizing.deleteMessage(mailbox.id, message),
      }
    : null;
  const isInSpam = folder?.role === 'spam';
  const folders = store.folders(mailbox.id) ?? [];
  const tagged = folders.filter((each) => messages.some((message) => message.folderId === each.id && !message.isDraft));
  const { shown, hiddenCount } = expansion.shownOf(messages);

  return (
    <main class="reader" aria-busy={!isLoaded}>
      <div class={`reader-bar${isLoaded ? '' : ' is-loading'}`} role="toolbar" aria-label={texts.actions.label}>
        <IconButton class="only-phone" icon="back" label={texts.actions.back} onClick={onBack} />
        {canEdit && row && (
          <>
            {isInArchive || discardedFolderId ? (
              <IconButton
                icon="inbox"
                label={isInSpam ? texts.actions.notSpam : texts.actions.moveToInbox}
                onClick={() => leaveAfter(organizing.moveToInbox(rows))}
              />
            ) : (
              <IconButton icon="archive" label={texts.actions.archive} onClick={archive} />
            )}
            {!isInSpam && (
              <IconButton
                class="only-desktop"
                icon="spam"
                label={texts.actions.spam}
                onClick={() => leaveAfter(organizing.reportSpam(rows))}
              />
            )}
            <IconButton
              icon="trash"
              label={discardedFolderId ? texts.actions.deleteForever : texts.actions.delete}
              onClick={remove}
            />
            <span class="divider-v only-desktop" />
            <IconButton icon="mail" label={texts.actions.unread} onClick={markUnread} />
            <MovePicker
              mailboxId={mailbox.id}
              currentFolderId={row.folderId}
              openRequest={moveRequest}
              onChoose={(chosen) => leaveAfter(organizing.move(rows, chosen))}
            />
            <IconButton
              icon="star"
              label={row.isFlagged ? texts.actions.unflag : texts.actions.flag}
              class={row.isFlagged ? 'is-flagged' : undefined}
              isFilled={row.isFlagged}
              aria-pressed={row.isFlagged}
              onClick={toggleFlag}
            />
          </>
        )}
        <Menu
          label={texts.actions.more}
          align="end"
          trigger={(trigger) => <IconButton icon="more" label={texts.actions.more} {...trigger} />}
        >
          {(close) => (
            <>
              {canEdit && !isInSpam && (
                <MenuItem
                  icon="spam"
                  label={texts.actions.spam}
                  onChoose={() => {
                    close();
                    leaveAfter(organizing.reportSpam(rows));
                  }}
                />
              )}
              <MenuItem
                icon="file"
                label={texts.actions.print}
                onChoose={() => {
                  close();
                  expansion.expandAll(messages);
                  setTimeout(() => window.print(), 300);
                }}
              />
            </>
          )}
        </Menu>
        {neighbors && (
          <div class="reader-bar-end only-desktop">
            <span>{texts.actions.position(neighbors.position, neighbors.count)}</span>
            <IconButton
              icon="chevron-left"
              label={texts.actions.newer}
              disabled={!neighbors.newer}
              onClick={() => neighbors.newer && onOpen(neighbors.newer)}
            />
            <IconButton
              icon="chevron-right"
              label={texts.actions.older}
              disabled={!neighbors.older}
              onClick={() => neighbors.older && onOpen(neighbors.older)}
            />
          </div>
        )}
      </div>
      <div class="reader-scroll" ref={scroller}>
        <article class="conv">
          <header class="conv-head">
            <div class="grow">
              <h1>{(messages[0] ?? row?.latest)?.subject?.trim() || (isLoaded || row ? texts.list.noSubject : '')}</h1>
              <div class="conv-tags">
                {tagged.map((each) => (
                  <span class={`tag${each.role ? '' : ' tag-accent'}`} key={each.id}>
                    {folderName(each, texts)}
                  </span>
                ))}
                {isWaiting && (
                  <span class="tag tag-ai">
                    <Icon name="spark" size="sm" />
                    {texts.approval.waiting}
                  </span>
                )}
              </div>
            </div>
          </header>
          {!isLoaded && (
            <section class="msg">
              <div class="mail-body">
                <LoadingLines />
              </div>
            </section>
          )}
          {shown.map((message, index) => {
            const approval = approvals.find((each) => each.draftId === message.id);
            if (approval) {
              return (
                <ApprovalCard
                  key={approval.id}
                  mailbox={mailbox}
                  approval={approval}
                  summary={message}
                  canDecide={canEdit}
                  onDecided={() => messages.length === 1 && onLeft()}
                  compose={compose}
                />
              );
            }
            if (message.isDraft) {
              const open = canEdit ? () => void composing.openDraft(mailbox, message.id) : null;
              return <DraftCard key={message.id} summary={message} onOpen={open} />;
            }
            return (
              <Fragment key={message.id}>
                {index === 1 && hiddenCount > 0 && (
                  <button type="button" class="older-messages" onClick={expansion.showAll}>
                    {texts.reader.olderMessages(hiddenCount)}
                  </button>
                )}
                <MessageCard
                  mailbox={mailbox}
                  summary={message}
                  isExpanded={expansion.isExpanded(message)}
                  isOnly={messages.length === 1}
                  isInSpam={isInSpam}
                  actions={messageActions}
                  onToggle={() => expansion.toggle(message)}
                  compose={compose}
                />
              </Fragment>
            );
          })}
          {canEdit && last && (
            <div class={`reply-actions${isWaiting ? ' only-desktop' : ''}`}>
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
        </article>
      </div>
    </main>
  );
}

function missedSomebody({ deliveryState }: MessageSummary): boolean {
  return deliveryState === 'failed' || deliveryState === 'partly_delivered';
}

function useExpansion(messages: MessageSummary[]) {
  const [chosen, setChosen] = useState<Map<string, boolean>>(new Map());
  const [showsAll, setShowsAll] = useState(false);
  const known = useRef(new Set<string>());
  const unreadAtFirst = useRef(new Set<string>());
  for (const message of messages) {
    if (known.current.has(message.id)) continue;
    known.current.add(message.id);
    if (!message.isSeen) unreadAtFirst.current.add(message.id);
  }
  const lastId = messages.findLast((message) => !message.isDraft)?.id;
  const isExpanded = (message: MessageSummary) =>
    chosen.get(message.id) ?? (message.id === lastId || unreadAtFirst.current.has(message.id) || missedSomebody(message));
  const firstOpen = messages.findIndex((message) => message.isDraft || isExpanded(message));
  const hiddenEnd = showsAll || firstOpen <= MOST_SHOWN_COLLAPSED ? 1 : firstOpen - 1;
  return {
    isExpanded,
    toggle: (message: MessageSummary) => setChosen((map) => new Map(map).set(message.id, !isExpanded(message))),
    showAll: () => setShowsAll(true),
    expandAll: (all: MessageSummary[]) => {
      setShowsAll(true);
      setChosen(new Map(all.map((message) => [message.id, true])));
    },
    shownOf: (all: MessageSummary[]) => ({
      shown: hiddenEnd > 1 ? [...all.slice(0, 1), ...all.slice(hiddenEnd)] : all,
      hiddenCount: hiddenEnd - 1,
    }),
  };
}
