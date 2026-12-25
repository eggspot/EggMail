import { Each, Show, WindowedEach, createRef, derived, effect, onEnd, onShown } from 'eggmail-ui';
import type { Child, Live, WindowedHandle } from 'eggmail-ui';
import { useText } from '../i18n';
import { observed } from '../lib/observable';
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

const LOAD_AHEAD = '600px';

export interface ListPart {
  key: string;
  title: string | null;
  mailboxId: string;
  query: ListQuery | null;
  list: MailList;
}

export interface Selection {
  keys: Live<ReadonlySet<string>>;
  set: (keys: ReadonlySet<string>) => void;
}

interface ThreadListProps {
  parts: Live<ListPart[]>;
  view: Live<string>;
  search: Live<string>;
  words: Live<string[]>;
  openThreadId: Live<string | null>;
  showsFolders: Live<boolean>;
  showsRecipients: Live<boolean>;
  selection: Selection;
  focusedKey: Live<string | null>;
  onFocus: (key: string) => void;
  onOpen: (row: Row) => void;
  onOpenDraft: Live<((row: Row) => void) | null>;
  actionsFor: (row: Row) => RowActions | null;
  top: () => Child;
  empty: () => Child;
}

export function rowsOfParts(parts: ListPart[]): Row[] {
  return parts.flatMap((part) => part.list.rows);
}

export function ThreadList(props: ThreadListProps) {
  const { parts, view, search, words, openThreadId, selection, focusedKey, onFocus, onOpen, onOpenDraft } = props;
  const { store, timers } = useApp();
  const texts = useText();
  const root = createRef<HTMLUListElement>();
  const handles = new Map<string, WindowedHandle>();
  let lastToggled: string | null = null;
  const rows = derived(() => rowsOfParts(parts()));
  const isLoadingFirst = derived(() => parts().some((part) => part.list.isLoading && part.list.loadedAt === null));
  const isWaiting = derived(() => isLoadingFirst() && rows().length === 0);
  const isEmpty = derived(
    () => rows().length === 0 && !isLoadingFirst() && parts().every((part) => part.list.error === undefined),
  );
  const isSelecting = derived(() => selection.keys().size > 0);

  const focused = () => rows().find((row) => row.key === focusedKey());
  const openRow = (row: Row) => (onOpenDraft() ?? onOpen)(row);
  const go = (step: number) => {
    const all = rows();
    const from = all.findIndex((row) => row.key === focusedKey());
    const next = all[from < 0 ? 0 : Math.min(all.length - 1, Math.max(0, from + step))];
    if (!next) return;
    onFocus(next.key);
    if (openThreadId() && !onOpenDraft()) onOpen(next);
  };
  const toggle = (row: Row, isRange: boolean) => {
    const all = rows();
    const keys = new Set(selection.keys());
    const isOn = !keys.has(row.key);
    const positionOf = (key: string | null) => all.findIndex((each) => each.key === key);
    const [from, to] = [positionOf(lastToggled), positionOf(row.key)];
    const range = isRange && from >= 0 ? all.slice(Math.min(from, to), Math.max(from, to) + 1) : [row];
    for (const { key } of range) {
      if (isOn) keys.add(key);
      else keys.delete(key);
    }
    lastToggled = row.key;
    selection.set(keys);
  };

  useShortcuts({
    next: () => go(1),
    previous: () => go(-1),
    open: () => {
      const row = focused();
      if (row) openRow(row);
    },
    select: () => {
      const row = focused();
      if (row) toggle(row, false);
    },
  });

  effect(() => {
    const key = focusedKey();
    if (key) onShown(() => handles.forEach((handle) => handle.reveal(key)));
  });

  const isAiDraft = (row: Row) => store.approvals(row.mailboxId)?.some(({ draftId }) => draftId === row.latest.id) ?? false;
  const folderTag = (row: Row) => {
    const folder = props.showsFolders() ? store.folders(row.mailboxId)?.find(({ id }) => id === row.folderId) : null;
    return folder ? folderName(folder, texts) : null;
  };
  const drawRow = (row: Live<Row>) => (
    <ThreadRow
      row={row}
      href={() => mailPath(row().mailboxId, view(), row().threadId, search())}
      words={words}
      folderTag={observed(store, () => folderTag(row()))}
      showsRecipients={props.showsRecipients}
      isOpen={derived(() => row().threadId === openThreadId())}
      isChecked={derived(() => selection.keys().has(row().key))}
      isFocused={derived(() => row().key === focusedKey())}
      isSelecting={isSelecting}
      isAiDraft={observed(store, () => isAiDraft(row()))}
      dueAt={observed(timers, () => timers.of(row().mailboxId).find((timer) => timer.messageId === row().latest.id)?.dueAt)}
      actions={observed(store, () => props.actionsFor(row()))}
      onToggle={toggle}
      onOpen={(opened, event) => {
        onFocus(opened.key);
        const openDraft = onOpenDraft();
        if (!openDraft) return;
        event.preventDefault();
        openDraft(opened);
      }}
    />
  );

  return () =>
    isWaiting() ? (
      <LoadingRows label={texts.list.loadingLabel} />
    ) : (
      <ul class="thread-list" ref={root}>
        {props.top}
        <Each of={parts} by={(part) => part.key}>
          {(part) => <Part part={part} scroller={() => root.current} handles={handles} drawRow={drawRow} />}
        </Each>
        <Show when={isEmpty}>{() => <li class="thread-list-empty">{props.empty}</li>}</Show>
      </ul>
    );
}

interface PartProps {
  part: Live<ListPart>;
  scroller: () => HTMLElement | null;
  handles: Map<string, WindowedHandle>;
  drawRow: (row: Live<Row>) => Child;
}

function Part({ part, scroller, handles, drawRow }: PartProps) {
  const { store } = useApp();
  const texts = useText();
  const { key } = part();
  const list = derived(() => part().list);
  const rows = derived(() => list().rows);
  const count = derived(() => rows().length);
  const title = derived(() => (count() ? part().title : null));
  const hasMore = derived(() => list().nextCursor !== null);
  const isLoadingMore = derived(() => list().isLoadingMore);
  const problem = observed(store, () => (store.isOnline ? list().error : undefined));
  const loadMore = () => {
    const { mailboxId, query } = part();
    if (query) void store.loadMore(mailboxId, query);
  };
  const reload = () => {
    const { mailboxId, query } = part();
    if (query) void store.reloadList(mailboxId, query);
  };
  onEnd(() => handles.delete(key));
  return (
    <>
      {() => title() && <ListSection>{title()}</ListSection>}
      <WindowedEach of={rows} by={(row) => row.key} scroller={scroller} gap="li" handle={(handle) => handles.set(key, handle)}>
        {drawRow}
      </WindowedEach>
      {() =>
        problem() !== undefined && (
          <li class="thread-list-note">
            <ProblemBanner error={problem} onRetry={reload} />
          </li>
        )
      }
      <Show when={hasMore}>
        {() => <MoreRows count={count} isLoading={isLoadingMore} onWanted={loadMore} label={texts.list.loadMore} />}
      </Show>
    </>
  );
}

interface MoreRowsProps {
  count: Live<number>;
  isLoading: Live<boolean>;
  label: string;
  onWanted: () => void;
}

function MoreRows({ count, isLoading, label, onWanted }: MoreRowsProps) {
  const end = createRef<HTMLLIElement>();
  effect(() => {
    count();
    onShown(() => {
      if (!end.current || !('IntersectionObserver' in window)) return;
      const watcher = new IntersectionObserver((entries) => {
        if (entries.some((entry) => entry.isIntersecting)) onWanted();
      }, { rootMargin: LOAD_AHEAD });
      watcher.observe(end.current);
      onEnd(() => watcher.disconnect());
    });
  });
  return (
    <li class="thread-list-note" ref={end}>
      <Button kind="ghost" size="sm" isBusy={isLoading} onClick={onWanted}>
        {label}
      </Button>
    </li>
  );
}
