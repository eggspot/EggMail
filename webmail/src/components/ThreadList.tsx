import type { ComponentChildren } from 'preact';
import { useEffect, useMemo, useRef } from 'preact/hooks';
import { useText } from '../i18n';
import { mailPath } from '../lib/places';
import { useApp, useShortcuts } from '../state/app';
import type { MailList, ListQuery } from '../state/mail';
import type { Row } from '../state/rows';
import { ProblemBanner } from './Banner';
import { Button } from './Button';
import { folderName } from './FolderIcon';
import { LoadingRows } from './Placeholder';
import { ListSection, ThreadRow } from './ThreadRow';
import type { RowActions } from './ThreadRow';

export interface ListPart {
  key: string;
  title: string | null;
  mailboxId: string;
  query: ListQuery | null;
  list: MailList;
}

export interface Selection {
  keys: Set<string>;
  set: (keys: Set<string>) => void;
}

interface ThreadListProps {
  parts: ListPart[];
  view: string;
  search: string;
  words: string[];
  openThreadId: string | null;
  showsFolders: boolean;
  showsRecipients: boolean;
  selection: Selection;
  focusedKey: string | null;
  onFocus: (key: string) => void;
  onOpen: (row: Row) => void;
  onOpenDraft: ((row: Row) => void) | null;
  actionsFor: (row: Row) => RowActions | null;
  top?: ComponentChildren;
  empty: ComponentChildren;
}

export function rowsOfParts(parts: ListPart[]): Row[] {
  return parts.flatMap((part) => part.list.rows);
}

export function ThreadList(props: ThreadListProps) {
  const { parts, view, search, words, openThreadId, selection, focusedKey, onFocus, onOpen, onOpenDraft } = props;
  const { store } = useApp();
  const texts = useText();
  const root = useRef<HTMLUListElement>(null);
  const lastToggled = useRef<string | null>(null);
  const rows = useMemo(() => rowsOfParts(parts), [parts]);
  const isLoadingFirst = parts.some((part) => part.list.isLoading && part.list.loadedAt === null);
  const isEmpty = rows.length === 0 && !isLoadingFirst && parts.every((part) => part.list.error === undefined);

  const openRow = (row: Row) => (onOpenDraft ? onOpenDraft(row) : onOpen(row));
  const focused = rows.find((row) => row.key === focusedKey);
  const go = (step: number) => {
    const from = rows.findIndex((row) => row.key === focusedKey);
    const next = rows[from < 0 ? 0 : Math.min(rows.length - 1, Math.max(0, from + step))];
    if (!next) return;
    onFocus(next.key);
    if (openThreadId && !onOpenDraft) onOpen(next);
  };
  const toggle = (row: Row, isRange: boolean) => {
    const keys = new Set(selection.keys);
    const isOn = !keys.has(row.key);
    const [from, to] = [rows.findIndex((each) => each.key === lastToggled.current), rows.indexOf(row)];
    const range = isRange && from >= 0 ? rows.slice(Math.min(from, to), Math.max(from, to) + 1) : [row];
    for (const { key } of range) {
      if (isOn) keys.add(key);
      else keys.delete(key);
    }
    lastToggled.current = row.key;
    selection.set(keys);
  };

  useShortcuts({
    next: () => go(1),
    previous: () => go(-1),
    open: () => focused && openRow(focused),
    select: () => focused && toggle(focused, false),
  });

  useEffect(() => {
    if (!focusedKey) return;
    const item = [...(root.current?.children ?? [])].find((child) => (child as HTMLElement).dataset.key === focusedKey);
    item?.scrollIntoView?.({ block: 'nearest' });
  }, [focusedKey]);

  if (isLoadingFirst && !rows.length) return <LoadingRows label={texts.list.loadingLabel} />;
  return (
    <ul class="thread-list" ref={root}>
      {props.top}
      {parts.map((part) => (
        <Part key={part.key} part={part} title={part.title !== null && part.list.rows.length ? part.title : null}>
          {part.list.rows.map((row) => {
            const folder = props.showsFolders ? store.folders(row.mailboxId)?.find(({ id }) => id === row.folderId) : null;
            const isAiDraft = store.approvals(row.mailboxId)?.some(({ draftId }) => draftId === row.latest.id) ?? false;
            return (
              <ThreadRow
                key={row.key}
                row={row}
                href={mailPath(row.mailboxId, view, row.threadId, search)}
                words={words}
                folderTag={folder ? folderName(folder, texts) : null}
                showsRecipients={props.showsRecipients}
                isOpen={row.threadId === openThreadId}
                isChecked={selection.keys.has(row.key)}
                isFocused={row.key === focusedKey}
                isSelecting={selection.keys.size > 0}
                isAiDraft={isAiDraft}
                actions={props.actionsFor(row)}
                onToggle={toggle}
                onOpen={(opened, event) => {
                  onFocus(opened.key);
                  if (!onOpenDraft) return;
                  event.preventDefault();
                  onOpenDraft(opened);
                }}
              />
            );
          })}
        </Part>
      ))}
      {isEmpty && <li class="thread-list-empty">{props.empty}</li>}
    </ul>
  );
}

function Part({ part, title, children }: { part: ListPart; title: string | null; children: ComponentChildren }) {
  const { store } = useApp();
  const texts = useText();
  const { list, mailboxId, query } = part;
  const end = useRef<HTMLLIElement>(null);
  const loadMore = () => query && void store.loadMore(mailboxId, query);
  const latest = useRef(loadMore);
  latest.current = loadMore;
  const hasMore = list.nextCursor !== null;

  useEffect(() => {
    if (!hasMore || !end.current || !('IntersectionObserver' in window)) return;
    const watcher = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) latest.current();
    }, { rootMargin: '600px' });
    watcher.observe(end.current);
    return () => watcher.disconnect();
  }, [hasMore, list.rows.length]);

  return (
    <>
      {title && <ListSection>{title}</ListSection>}
      {children}
      {list.error !== undefined && store.isOnline && (
        <li class="thread-list-note">
          <ProblemBanner error={list.error} onRetry={() => query && void store.reloadList(mailboxId, query)} />
        </li>
      )}
      {hasMore && (
        <li class="thread-list-note" ref={end}>
          <Button kind="ghost" size="sm" isBusy={list.isLoadingMore} onClick={loadMore}>
            {texts.list.loadMore}
          </Button>
        </li>
      )}
    </>
  );
}
