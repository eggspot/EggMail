import type { ComponentChildren } from 'preact';
import { useCallback, useEffect, useMemo, useState } from 'preact/hooks';
import type { Folder, Mailbox } from '../api/types';
import { Banner } from '../components/Banner';
import { BulkBar } from '../components/BulkBar';
import { Button, IconButton, LinkButton } from '../components/Button';
import { openFolderDialog } from '../components/FolderDialog';
import { folderName } from '../components/FolderIcon';
import { Icon } from '../components/Icon';
import type { IconName } from '../components/Icon';
import { OutboxRows } from '../components/OutboxRows';
import { Placeholder } from '../components/Placeholder';
import { canWrite } from '../components/Rail';
import { Reader } from '../components/Reader';
import type { Neighbors } from '../components/Reader';
import { SEARCH_HINTS } from '../components/SearchBox';
import { SearchFilters } from '../components/SearchFilters';
import { rowsOfParts, ThreadList } from '../components/ThreadList';
import type { ListPart } from '../components/ThreadList';
import { useFormats, useText } from '../i18n';
import type { Texts } from '../i18n';
import { useTitle } from '../lib/hooks';
import { searchedWords } from '../lib/matches';
import { useVersion } from '../lib/observable';
import { APPROVALS, FLAGGED, SEARCH, settingsPath } from '../lib/places';
import { isEmptySearch, searchIn } from '../lib/searchChoice';
import type { SearchChoice } from '../lib/searchChoice';
import { folderNamed } from '../lib/shapes';
import { useApp, useShortcuts } from '../state/app';
import type { ListFilter, ListQuery, MailList } from '../state/mail';
import { rowsOfDrafts } from '../state/rows';
import type { Row } from '../state/rows';
import { useLists } from '../state/useLists';

const PHONE = '(max-width: 760px)';

const FILTERS: { filter: ListFilter; icon?: IconName }[] = [
  { filter: 'all' },
  { filter: 'unread' },
  { filter: 'flagged', icon: 'star' },
  { filter: 'attachments', icon: 'clip' },
];

export function isPhone(): boolean {
  return window.matchMedia?.(PHONE).matches ?? false;
}

export interface MailProps {
  mailbox: Mailbox;
  view: string;
  threadId: string | null;
  search: string;
  choice: SearchChoice;
  go: (view: string, threadId: string | null, isReplacing?: boolean) => void;
  openRow: (row: Row) => void;
  changeSearch: (change: Partial<SearchChoice>) => void;
}

export function viewTitle(view: string, folder: Folder | undefined, texts: Texts): string {
  if (view === FLAGGED) return texts.flagged;
  if (view === APPROVALS) return texts.approvals;
  if (view === SEARCH) return texts.search.open;
  return folder ? folderName(folder, texts) : '';
}

function useParts(props: MailProps, folder: Folder | undefined, filter: ListFilter): ListPart[] {
  const { mailbox, view, choice } = props;
  const { store } = useApp();
  const version = useVersion(store);
  const wanted: { mailboxId: string; query: ListQuery }[] = [];
  if (view === SEARCH) {
    const mailboxes = choice.isOneMailbox ? [mailbox] : store.mailboxes;
    for (const { id } of isEmptySearch(choice) ? [] : mailboxes) {
      const query = searchIn(store.folders(id), choice, new Date());
      if (query) wanted.push({ mailboxId: id, query: { kind: 'search', query } });
    }
  } else if (view === FLAGGED) {
    wanted.push({ mailboxId: mailbox.id, query: { kind: 'flagged' } });
  } else if (folder) {
    const query: ListQuery =
      folder.role === 'drafts' ? { kind: 'drafts', folderId: folder.id } : { kind: 'folder', folderId: folder.id, filter };
    wanted.push({ mailboxId: mailbox.id, query });
  }
  useLists(store, wanted);
  const wantedKey = JSON.stringify(wanted);
  return useMemo(() => {
    if (view === APPROVALS) {
      const approvals = store.approvals(mailbox.id);
      const list: MailList = {
        rows: rowsOfDrafts(mailbox.id, approvals?.map((approval) => approval.draft) ?? []),
        nextCursor: null,
        isLoading: !approvals,
        isLoadingMore: false,
        error: undefined,
        loadedAt: approvals ? Date.now() : null,
      };
      return [{ key: APPROVALS, title: null, mailboxId: mailbox.id, query: null, list }];
    }
    return wanted.map(({ mailboxId, query }) => {
      const list = store.list(mailboxId, query);
      const address = store.mailbox(mailboxId)?.address ?? '';
      const title = wanted.length > 1 ? `${address} · ${list.rows.length}${list.nextCursor ? '+' : ''}` : null;
      return { key: mailboxId, title, mailboxId, query, list };
    });
  }, [version, wantedKey, view, mailbox.id, store]);
}

export function Mail(props: MailProps) {
  const { mailbox, view, threadId, search, choice, go, openRow, changeSearch } = props;
  const app = useApp();
  const { store, organizing, composing, toasts } = app;
  const texts = useText();
  const { number } = useFormats();
  const [filter, setFilter] = useState<ListFilter>('all');
  const [checked, setChecked] = useState<Set<string>>(new Set());
  const [focusedKey, setFocusedKey] = useState<string | null>(null);
  const folders = store.folders(mailbox.id);
  const folder = folderNamed(folders ?? [], view);
  const parts = useParts(props, folder, filter);
  const rows = rowsOfParts(parts);
  const isSearch = view === SEARCH;
  const isDraftList = folder?.role === 'drafts';
  const canEdit = canWrite(mailbox);
  const title = viewTitle(view, folder, texts);
  const unread = mailbox.unseenCount;
  useTitle(unread ? `(${number(unread)}) ${title}` : title);

  useEffect(() => {
    setChecked(new Set());
    setFocusedKey(null);
    setFilter('all');
  }, [isSearch || mailbox.id, view]);
  useEffect(() => setChecked(new Set()), [search, filter]);

  const isKnownView = isSearch || view === FLAGGED || view === APPROVALS || folder !== undefined;
  useEffect(() => {
    if (folders && !isKnownView) go('inbox', null, true);
  }, [folders, isKnownView]);

  const chosen = rows.filter((row) => checked.has(row.key));
  const position = rows.findIndex((row) => row.threadId === threadId);
  const openedRow = rows[position] ?? null;
  const neighbors: Neighbors | null = openedRow && {
    newer: rows[position - 1] ?? null,
    older: rows[position + 1] ?? null,
    position: position + 1,
    count: `${number(rows.length)}${parts.some((part) => part.list.nextCursor) ? '+' : ''}`,
  };
  const folderOfOpened = openedRow
    ? (store.folders(openedRow.mailboxId)?.find(({ id }) => id === openedRow.folderId) ?? null)
    : (folder ?? null);

  const back = useCallback(() => go(view, null), [go, view]);
  const leave = () => {
    const next = neighbors?.older ?? neighbors?.newer;
    if (!next || isPhone() || isDraftList) return back();
    setFocusedKey(next.key);
    openRow(next);
  };

  const actionsFor = useCallback(
    (row: Row) => {
      const owner = store.mailbox(row.mailboxId);
      if (!owner || !canWrite(owner)) return null;
      const leaveIfOpen = (isDone: boolean) => {
        if (isDone && row.threadId === threadId) back();
      };
      return {
        ...(row.latest.isDraft || organizing.isDiscarded(row)
          ? {}
          : { archive: (one: Row) => leaveIfOpen(organizing.archive([one])) }),
        delete: (one: Row) => void organizing.delete([one]).then(leaveIfOpen),
        toggleSeen: (one: Row) => {
          organizing.change([one], { isSeen: one.unseenCount > 0 });
          if (one.unseenCount === 0) leaveIfOpen(true);
        },
        toggleFlag: (one: Row) => organizing.change([one], { isFlagged: !one.isFlagged }),
      };
    },
    [store, organizing, threadId, back],
  );

  const target = chosen.length ? chosen : rows.filter((row) => row.key === focusedKey);
  const clear = (isDone: boolean) => {
    if (isDone) setChecked(new Set());
  };
  useShortcuts(
    {
      archive: () => clear(organizing.archive(target)),
      delete: () => void organizing.delete(target).then(clear),
      flag: () => organizing.change(target, { isFlagged: !target.every((row) => row.isFlagged) }),
      unread: () => organizing.change(target, { isSeen: false }),
    },
    canEdit && target.length > 0 && !threadId,
  );
  useShortcuts({
    undo: () => toasts.current?.action?.label === texts.undo && toasts.runAction(),
    compose: () => canEdit && void composing.startNew(mailbox),
    inbox: () => go('inbox', null),
    drafts: () => go('drafts', null),
    sent: () => go('sent', null),
  });

  const openDraft = isDraftList && canEdit ? (row: Row) => void composing.openDraft(mailbox, row.latest.id) : null;
  const words = isSearch ? searchedWords(choice.words) : [];
  const isUpdating = parts.some((part) => part.list.isLoading);
  const refresh = () => {
    for (const { mailboxId, query } of parts) if (query) void store.reloadList(mailboxId, query);
    if (view === APPROVALS) void store.refreshApprovals(mailbox.id);
  };

  return (
    <>
      <section class="list-pane" aria-label={texts.list.label}>
        {isUpdating && <div class="loading-bar" role="progressbar" aria-label={texts.loading} />}
        <OfflineBanner />
        <div class="list-head">
          {chosen.length > 0 ? (
            <BulkBar
              rows={chosen}
              isAll={chosen.length === rows.length}
              isDraftList={isDraftList || view === APPROVALS}
              onToggleAll={() => setChecked(new Set(chosen.length === rows.length ? [] : rows.map((row) => row.key)))}
              onDone={() => setChecked(new Set())}
            />
          ) : (
            <ListTitle
              title={title}
              parts={parts}
              searchWords={isSearch && !isEmptySearch(choice) ? choice.words : null}
              isSearch={isSearch}
              onRefresh={refresh}
            />
          )}
          {isSearch && <SearchFilters mailbox={mailbox} choice={choice} onChange={changeSearch} />}
          {folder && !isDraftList && (
            <div class="chips">
              {FILTERS.map((each) => (
                <button
                  key={each.filter}
                  type="button"
                  class={`chip${filter === each.filter ? ' is-on' : ''}`}
                  aria-pressed={filter === each.filter}
                  onClick={() => setFilter(each.filter)}
                >
                  {each.icon && <Icon name={each.icon} size="sm" />}
                  {texts.list[each.filter]}
                </button>
              ))}
            </div>
          )}
          {folder && canEdit && (
            <FolderTools
              folder={folder}
              onEmpty={() => void organizing.empty(mailbox.id, folder)}
              onRename={() => openFolderDialog(app, { mailboxId: mailbox.id, folder })}
              onDelete={() => void organizing.deleteFolder(mailbox.id, folder).then((isDone) => isDone && go('inbox', null))}
            />
          )}
        </div>
        {!isSearch && !canEdit && (
          <Banner kind="warn" icon="eye" class="banner-flat">
            {mailbox.status === 'suspended' ? texts.list.suspended : texts.list.onlyReading}
          </Banner>
        )}
        {isSearch && isEmptySearch(choice) ? (
          <Placeholder icon="search" title={texts.search.label} text={texts.search.pickText}>
            <SearchHints />
          </Placeholder>
        ) : (
          <ThreadList
            parts={parts}
            view={view}
            search={search}
            words={words}
            openThreadId={threadId}
            showsFolders={isSearch || view === FLAGGED}
            showsRecipients={folder?.role === 'sent' || isDraftList || view === APPROVALS}
            selection={{ keys: checked, set: setChecked }}
            focusedKey={focusedKey}
            onFocus={setFocusedKey}
            onOpen={openRow}
            onOpenDraft={openDraft}
            actionsFor={actionsFor}
            top={isSearch ? null : <OutboxRows mailboxId={mailbox.id} />}
            empty={
              <EmptyList view={view} folder={folder} isFiltered={filter !== 'all'} choice={choice} canEdit={canEdit}>
                {filter !== 'all' && <Button onClick={() => setFilter('all')}>{texts.list.showAll}</Button>}
                {isSearch && !choice.isEverywhere && !choice.folder && (
                  <Button onClick={() => changeSearch({ isEverywhere: true })}>{texts.search.includeDiscarded}</Button>
                )}
              </EmptyList>
            }
          />
        )}
      </section>
      {threadId ? (
        <Reader
          key={threadId}
          mailbox={mailbox}
          threadId={threadId}
          folder={folderOfOpened}
          row={openedRow}
          neighbors={neighbors}
          onOpen={openRow}
          onBack={back}
          onLeft={leave}
        />
      ) : (
        <EmptyReader isSearch={isSearch} />
      )}
      {canEdit && (
        <button class="fab only-phone" type="button" onClick={() => void composing.startNew(mailbox)}>
          <Icon name="pencil" />
          <span>{texts.compose}</span>
        </button>
      )}
    </>
  );
}

function OfflineBanner() {
  const { store, outbox } = useApp();
  const { offline } = useText();
  useVersion(store);
  useVersion(outbox);
  if (store.isOnline) return null;
  const waiting = outbox.items.filter((item) => item.state === 'waiting').length;
  return (
    <Banner kind="warn" icon="offline" class="banner-flat" title={offline.title}>
      {[offline.text, offline.waiting(waiting, store.waitingEdits)].filter(Boolean).join(' ')}
    </Banner>
  );
}

function ListTitle({ title, parts, searchWords, isSearch, onRefresh }: {
  title: string;
  parts: ListPart[];
  searchWords: string | null;
  isSearch: boolean;
  onRefresh: () => void;
}) {
  const texts = useText();
  const { clock } = useFormats();
  const lists = parts.map((part) => part.list);
  const isFirstLoad = lists.some((list) => list.isLoading && list.loadedAt === null);
  const times = lists.map((list) => list.loadedAt).filter((time) => time !== null);
  const count = lists.reduce((sum, list) => sum + list.rows.length, 0);
  const hasMore = lists.some((list) => list.nextCursor !== null);
  const updated = times.length ? texts.list.updatedAt(clock(new Date(Math.min(...times)))) : '';
  const heading = searchWords !== null && !isFirstLoad ? texts.search.results(count, hasMore) : title;
  const note = searchWords !== null ? (searchWords ? texts.search.for(searchWords) : '') : updated;
  return (
    <div class={`list-title${isSearch ? '' : ' only-desktop'}`}>
      <h2 class="truncate">{heading}</h2>
      <span class="muted small grow truncate" aria-live={isSearch ? 'polite' : undefined}>
        {isFirstLoad ? texts.loading : note}
      </span>
      <IconButton class="only-desktop" icon="refresh" label={texts.list.refresh} onClick={onRefresh} />
    </div>
  );
}

function FolderTools({ folder, onEmpty, onRename, onDelete }: {
  folder: Folder;
  onEmpty: () => void;
  onRename: () => void;
  onDelete: () => void;
}) {
  const { folder: words } = useText();
  if (folder.role === 'trash' || folder.role === 'spam') {
    if (!folder.messageCount) return null;
    return (
      <div class="folder-tools">
        <LinkButton onClick={onEmpty}>{folder.role === 'trash' ? words.emptyTrash : words.emptySpam}</LinkButton>
      </div>
    );
  }
  if (folder.role) return null;
  return (
    <div class="folder-tools" role="group" aria-label={words.options}>
      <LinkButton onClick={onRename}>{words.rename}</LinkButton>
      <LinkButton onClick={onDelete}>{words.delete}</LinkButton>
    </div>
  );
}

function SearchHints() {
  const { search } = useText();
  return (
    <dl class="search-hint-list">
      {SEARCH_HINTS.map(([operator, hint]) => (
        <div key={operator}>
          <dt>
            <code>{operator}</code>
          </dt>
          <dd>{search.hints[hint]}</dd>
        </div>
      ))}
    </dl>
  );
}

function EmptyList({ view, folder, isFiltered, choice, canEdit, children }: {
  view: string;
  folder: Folder | undefined;
  isFiltered: boolean;
  choice: SearchChoice;
  canEdit: boolean;
  children: ComponentChildren;
}) {
  const { list, search } = useText();
  const { session } = useApp();
  if (view === SEARCH) {
    return (
      <Placeholder icon="search" title={search.none} text={choice.isEverywhere ? undefined : search.noneText}>
        {children}
      </Placeholder>
    );
  }
  const name = isFiltered ? 'filtered' : (folder?.role ?? (folder ? 'folder' : view));
  const words = list.empty[name];
  const icon: IconName = view === FLAGGED ? 'star' : view === APPROVALS ? 'spark' : 'inbox';
  const canImport = folder?.role === 'inbox' && !isFiltered && canEdit && session.capabilities?.mailImport;
  return (
    <Placeholder icon={icon} title={words?.title ?? ''} text={words?.text}>
      {children}
      {canImport && (
        <a class="btn btn-secondary" href={settingsPath('import')}>
          <Icon name="download" />
          {list.importMail}
        </a>
      )}
    </Placeholder>
  );
}

function EmptyReader({ isSearch }: { isSearch: boolean }) {
  const { reader, search } = useText();
  if (isSearch) {
    return (
      <main class="reader">
        <Placeholder icon="search" title={search.pick} text={search.pickText} />
      </main>
    );
  }
  return (
    <main class="reader">
      <Placeholder icon="mail-open" title={reader.none} text={reader.noneText}>
        <div class="placeholder-keys only-desktop">
          <span>
            <kbd>J</kbd> <kbd>K</kbd>
          </span>
          <span>{reader.keys.move}</span>
          <span>
            <kbd>C</kbd>
          </span>
          <span>{reader.keys.compose}</span>
          <span>
            <kbd>/</kbd>
          </span>
          <span>{reader.keys.search}</span>
          <span>
            <kbd>?</kbd>
          </span>
          <span>{reader.keys.all}</span>
        </div>
      </Placeholder>
    </main>
  );
}
