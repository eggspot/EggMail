import { Show, batch, classes, derived, effect, onEnd, state, untracked } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import type { Folder, Label, Mailbox } from '../api/types';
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
import { today } from '../lib/clock';
import { pageTitle } from '../lib/hooks';
import { searchedWords } from '../lib/matches';
import { observed } from '../lib/observable';
import { APPROVALS, FLAGGED, HELD, SEARCH, labelOfView, settingsPath } from '../lib/places';
import { isEmptySearch, searchIn } from '../lib/searchChoice';
import type { SearchChoice } from '../lib/searchChoice';
import { folderNamed } from '../lib/shapes';
import { useApp, useShortcuts } from '../state/app';
import type { ListFilter, ListQuery, MailList, MailStore } from '../state/mail';
import { rowsOfDrafts } from '../state/rows';
import type { Row } from '../state/rows';

const PHONE = '(max-width: 760px)';

const FILTERS: { filter: ListFilter; icon?: IconName }[] = [
  { filter: 'all' },
  { filter: 'unread' },
  { filter: 'flagged', icon: 'star' },
  { filter: 'attachments', icon: 'clip' },
];

const NOTHING_CHECKED: ReadonlySet<string> = new Set();

export function isPhone(): boolean {
  return window.matchMedia?.(PHONE).matches ?? false;
}

export interface MailProps {
  mailbox: Live<Mailbox>;
  view: Live<string>;
  threadId: Live<string | null>;
  search: Live<string>;
  choice: Live<SearchChoice>;
  go: (view: string, threadId: string | null, isReplacing?: boolean) => void;
  openRow: (row: Row) => void;
  changeSearch: (change: Partial<SearchChoice>) => void;
}

export function viewTitle(view: string, folder: Folder | undefined, labels: Label[], texts: Texts): string {
  const labelId = labelOfView(view);
  if (labelId) return labels.find((label) => label.id === labelId)?.name ?? '';
  if (view === HELD) return texts.held.title;
  if (view === FLAGGED) return texts.flagged;
  if (view === APPROVALS) return texts.approvals;
  if (view === SEARCH) return texts.search.open;
  return folder ? folderName(folder, texts) : '';
}

interface WantedList {
  mailboxId: string;
  query: ListQuery;
}

function searchesIn(store: MailStore, mailboxes: Mailbox[], choice: SearchChoice): WantedList[] {
  if (isEmptySearch(choice)) return [];
  return mailboxes.flatMap(({ id }) => {
    const query = searchIn(store.folders(id), choice, new Date());
    return query ? [{ mailboxId: id, query: { kind: 'search', query } satisfies ListQuery }] : [];
  });
}

function queryOfFolder(folder: Folder, filter: ListFilter): ListQuery {
  return folder.role === 'drafts' ? { kind: 'drafts', folderId: folder.id } : { kind: 'folder', folderId: folder.id, filter };
}

function approvalsPart(store: MailStore, mailboxId: string): ListPart {
  const approvals = store.approvals(mailboxId);
  const list: MailList = {
    rows: rowsOfDrafts(mailboxId, approvals?.map((approval) => approval.draft) ?? []),
    nextCursor: null,
    isLoading: !approvals,
    isLoadingMore: false,
    error: undefined,
    loadedAt: approvals ? Date.now() : null,
  };
  return { key: APPROVALS, title: null, mailboxId, query: null, list };
}

function partsOf(props: MailProps, folder: Live<Folder | undefined>, label: Live<Label | undefined>, filter: Live<ListFilter>): Live<ListPart[]> {
  const { mailbox, view, choice } = props;
  const { store } = useApp();
  const id = derived(() => mailbox().id);
  const wantedLists = observed(store, (): WantedList[] => {
    today();
    if (view() === SEARCH) return searchesIn(store, choice().isOneMailbox ? [mailbox()] : store.mailboxes, choice());
    if (view() === FLAGGED) return [{ mailboxId: id(), query: { kind: 'flagged' } }];
    const chosen = label();
    if (chosen) return [{ mailboxId: id(), query: { kind: 'label', keyword: chosen.keyword } }];
    const shown = folder();
    return shown ? [{ mailboxId: id(), query: queryOfFolder(shown, filter()) }] : [];
  });
  const wanted = derived(() => JSON.stringify(wantedLists()));
  effect(() => {
    wanted();
    const hides = untracked(() => wantedLists().map(({ mailboxId, query }) => store.showList(mailboxId, query)));
    onEnd(() => hides.forEach((hide) => hide()));
  });
  return observed(store, () => {
    if (view() === APPROVALS) return [approvalsPart(store, id())];
    const lists = wantedLists();
    return lists.map(({ mailboxId, query }) => {
      const list = store.list(mailboxId, query);
      const address = store.mailbox(mailboxId)?.address ?? '';
      const title = lists.length > 1 ? `${address} · ${list.rows.length}${list.nextCursor ? '+' : ''}` : null;
      return { key: mailboxId, title, mailboxId, query, list };
    });
  });
}

export function Mail(props: MailProps) {
  const { mailbox, view, threadId, search, choice, go, openRow, changeSearch } = props;
  const app = useApp();
  const { store, organizing, composing, toasts, labels, timers } = app;
  const texts = useText();
  const { number } = useFormats();
  const filter = state<ListFilter>('all');
  const checked = state(NOTHING_CHECKED);
  const focusedKey = state<string | null>(null);

  const id = derived(() => mailbox().id);
  const folders = observed(store, () => store.folders(id()));
  const folder = derived(() => folderNamed(folders() ?? [], view()));
  const known = observed(labels, () => labels.of(id()));
  const label = derived(() => known().find((each) => each.id === labelOfView(view())));
  const parts = partsOf(props, folder, label, filter);
  const rows = derived(() => rowsOfParts(parts()));
  const isSearch = derived(() => view() === SEARCH);
  const isEmptySearchShown = derived(() => isSearch() && isEmptySearch(choice()));
  const isDraftList = derived(() => folder()?.role === 'drafts');
  const canEdit = derived(() => canWrite(mailbox()));
  const title = derived(() => viewTitle(view(), folder(), known(), texts));
  const unread = derived(() => mailbox().unseenCount);
  pageTitle(() => (unread() ? `(${number(unread())}) ${title()}` : title()));

  const place = derived(() => `${isSearch() ? SEARCH : id()}/${view()}`);
  effect(() => {
    place();
    batch(() => {
      checked.set(NOTHING_CHECKED);
      focusedKey.set(null);
      filter.set('all');
    });
  });
  effect(() => {
    search();
    filter();
    checked.set(NOTHING_CHECKED);
  });

  const isMissingLabel = observed(labels, () => labelOfView(view()) !== null && labels.isLoaded(id()) && !label());
  const isMissingFolder = derived(
    () => folders() !== undefined && labelOfView(view()) === null && ![SEARCH, FLAGGED, APPROVALS].includes(view()) && !folder(),
  );
  const isUnknownView = derived(() => isMissingLabel() || isMissingFolder());
  effect(() => {
    if (folder()?.role === 'snoozed' || folder()?.role === 'scheduled') void timers.refresh(id());
  });
  effect(() => {
    if (isUnknownView()) untracked(() => go('inbox', null, true));
  });

  const chosen = derived(() => (checked().size ? rows().filter((row) => checked().has(row.key)) : []));
  const isChoosing = derived(() => chosen().length > 0);
  const isAllChosen = derived(() => chosen().length === rows().length);
  const position = derived(() => (threadId() ? rows().findIndex((row) => row.threadId === threadId()) : -1));
  const openedRow = derived(() => rows()[position()] ?? null);
  const neighbors = derived((): Neighbors | null =>
    openedRow()
      ? {
          newer: rows()[position() - 1] ?? null,
          older: rows()[position() + 1] ?? null,
          position: position() + 1,
          count: `${number(rows().length)}${parts().some((part) => part.list.nextCursor) ? '+' : ''}`,
        }
      : null,
  );
  const folderOfOpened = observed(store, () => {
    const row = openedRow();
    if (!row) return folder() ?? null;
    return store.folders(row.mailboxId)?.find((each) => each.id === row.folderId) ?? null;
  });

  const back = () => go(view(), null);
  const leave = (next: Row | null) => {
    if (!next || isPhone() || isDraftList()) return back();
    focusedKey.set(next.key);
    openRow(next);
  };
  const uncheck = () => checked.set(NOTHING_CHECKED);

  const leaveIfOpen = (row: Row, isDone: boolean) => {
    if (isDone && row.threadId === threadId()) back();
  };
  const everyAction = {
    archive: (row: Row) => leaveIfOpen(row, organizing.archive([row])),
    delete: (row: Row) => void organizing.delete([row]).then((isDone) => leaveIfOpen(row, isDone)),
    toggleSeen: (row: Row) => {
      organizing.change([row], { isSeen: row.unseenCount > 0 });
      if (row.unseenCount === 0) leaveIfOpen(row, true);
    },
    toggleFlag: (row: Row) => organizing.change([row], { isFlagged: !row.isFlagged }),
  };
  const withoutArchive = { ...everyAction, archive: undefined };
  const actionsFor = (row: Row) => {
    const owner = store.mailbox(row.mailboxId);
    if (!owner || !canWrite(owner)) return null;
    return row.latest.isDraft || organizing.isDiscarded(row) ? withoutArchive : everyAction;
  };

  const target = () => (isChoosing() ? chosen() : rows().filter((row) => row.key === focusedKey()));
  const uncheckAfter = (isDone: boolean) => {
    if (isDone) uncheck();
  };
  useShortcuts(
    {
      archive: () => uncheckAfter(organizing.archive(target())),
      delete: () => void organizing.delete(target()).then(uncheckAfter),
      flag: () => organizing.change(target(), { isFlagged: !target().every((row) => row.isFlagged) }),
      unread: () => organizing.change(target(), { isSeen: false }),
    },
    derived(() => canEdit() && !threadId() && target().length > 0),
  );
  const compose = () => {
    if (canEdit()) void composing.startNew(mailbox());
  };
  useShortcuts({
    undo: () => toasts.current?.action?.label === texts.undo && toasts.runAction(),
    compose,
    inbox: () => go('inbox', null),
    drafts: () => go('drafts', null),
    sent: () => go('sent', null),
  });

  const openDraft = (row: Row) => void composing.openDraft(mailbox(), row.latest.id);
  const isUpdating = derived(() => parts().some((part) => part.list.isLoading));
  const refresh = () => {
    for (const { mailboxId, query } of parts()) if (query) void store.reloadList(mailboxId, query);
    if (view() === APPROVALS) void store.refreshApprovals(id());
  };
  const isFilterable = derived(() => folder() !== undefined && !isDraftList());
  const editedFolder = derived(() => (canEdit() ? folder() : undefined));
  const readOnlyNote = derived(() => {
    if (isSearch() || canEdit()) return null;
    return mailbox().status === 'suspended' ? texts.list.suspended : texts.list.onlyReading;
  });
  const isShowingFolders = derived(() => isSearch() || view() === FLAGGED || label() !== undefined);
  const isShowingRecipients = derived(
    () => folder()?.role === 'sent' || folder()?.role === 'scheduled' || isDraftList() || view() === APPROVALS,
  );
  const words = derived(() => (isSearch() ? searchedWords(choice().words) : []));

  const emptyList = () => (
    <EmptyList view={view()} folder={folder()} isFiltered={filter() !== 'all'} choice={choice()} canEdit={canEdit()}>
      {filter() !== 'all' && <Button onClick={() => filter.set('all')}>{texts.list.showAll}</Button>}
      {isSearch() && !choice().isEverywhere && !choice().folder && (
        <Button onClick={() => changeSearch({ isEverywhere: true })}>{texts.search.includeDiscarded}</Button>
      )}
    </EmptyList>
  );

  return (
    <>
      <section class="list-pane" aria-label={texts.list.label}>
        {() => isUpdating() && <div class="loading-bar" role="progressbar" aria-label={texts.loading} />}
        <OfflineBanner />
        <div class="list-head">
          {() =>
            isChoosing() ? (
              <BulkBar
                rows={chosen}
                isAll={isAllChosen}
                isDraftList={() => isDraftList() || view() === APPROVALS}
                onToggleAll={() => checked.set(isAllChosen() ? NOTHING_CHECKED : new Set(rows().map((row) => row.key)))}
                onDone={uncheck}
              />
            ) : (
              <ListTitle
                title={title}
                parts={parts}
                searchWords={() => (isSearch() && !isEmptySearchShown() ? choice().words : null)}
                isSearch={isSearch}
                onRefresh={refresh}
              />
            )
          }
          <Show when={isSearch}>{() => <SearchFilters mailbox={mailbox} choice={choice} onChange={changeSearch} />}</Show>
          <Show when={isFilterable}>{() => <Filters filter={filter} onChoose={filter.set} />}</Show>
          <FolderTools
            folder={editedFolder}
            onEmpty={(chosenFolder) => void organizing.empty(id(), chosenFolder)}
            onRename={(chosenFolder) => openFolderDialog(app, { mailboxId: id(), folder: chosenFolder })}
            onDelete={(chosenFolder) =>
              void organizing.deleteFolder(id(), chosenFolder).then((isDone) => isDone && go('inbox', null))
            }
          />
        </div>
        {() =>
          readOnlyNote() && (
            <Banner kind="warn" icon="eye" class="banner-flat">
              {readOnlyNote()}
            </Banner>
          )
        }
        {() =>
          isEmptySearchShown() ? (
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
              showsFolders={isShowingFolders}
              showsRecipients={isShowingRecipients}
              selection={{ keys: checked, set: checked.set }}
              focusedKey={focusedKey}
              onFocus={focusedKey.set}
              onOpen={openRow}
              onOpenDraft={() => (isDraftList() && canEdit() ? openDraft : null)}
              actionsFor={actionsFor}
              top={() => !isSearch() && <OutboxRows mailboxId={id} />}
              empty={emptyList}
            />
          )
        }
      </section>
      {() => {
        const open = threadId();
        if (!open) return isSearch() ? <EmptySearchReader /> : <EmptyReader />;
        return (
          <Reader
            mailbox={mailbox}
            threadId={open}
            folder={folderOfOpened}
            row={openedRow}
            neighbors={neighbors}
            onOpen={openRow}
            onBack={back}
            onLeft={leave}
          />
        );
      }}
      <Show when={canEdit}>
        {() => (
          <button class="fab only-phone" type="button" onClick={compose}>
            <Icon name="pencil" />
            <span>{texts.compose}</span>
          </button>
        )}
      </Show>
    </>
  );
}

function Filters({ filter, onChoose }: { filter: Live<ListFilter>; onChoose: (filter: ListFilter) => void }) {
  const { list } = useText();
  return (
    <div class="chips">
      {FILTERS.map((each) => (
        <button
          type="button"
          class={classes('chip', () => filter() === each.filter && 'is-on')}
          aria-pressed={() => filter() === each.filter}
          onClick={() => onChoose(each.filter)}
        >
          {each.icon && <Icon name={each.icon} size="sm" />}
          {list[each.filter]}
        </button>
      ))}
    </div>
  );
}

function OfflineBanner() {
  const { store, outbox } = useApp();
  const { offline } = useText();
  const isOffline = observed(store, (state) => !state.isOnline);
  const waitingEdits = observed(store, (state) => state.waitingEdits);
  const waitingMail = observed(outbox, ({ items }) => items.filter((item) => item.state === 'waiting').length);
  return (
    <Show when={isOffline}>
      {() => (
        <Banner kind="warn" icon="offline" class="banner-flat" title={offline.title}>
          {() => [offline.text, offline.waiting(waitingMail(), waitingEdits())].filter(Boolean).join(' ')}
        </Banner>
      )}
    </Show>
  );
}

function ListTitle({ title, parts, searchWords, isSearch, onRefresh }: {
  title: Live<string>;
  parts: Live<ListPart[]>;
  searchWords: Live<string | null>;
  isSearch: Live<boolean>;
  onRefresh: () => void;
}) {
  const texts = useText();
  const { clock } = useFormats();
  const lists = () => parts().map((part) => part.list);
  const isFirstLoad = derived(() => lists().some((list) => list.isLoading && list.loadedAt === null));
  const heading = derived(() => {
    if (searchWords() === null || isFirstLoad()) return title();
    const count = lists().reduce((sum, list) => sum + list.rows.length, 0);
    return texts.search.results(count, lists().some((list) => list.nextCursor !== null));
  });
  const note = derived(() => {
    if (isFirstLoad()) return texts.loading;
    const typed = searchWords();
    if (typed !== null) return typed ? texts.search.for(typed) : '';
    const times = lists().flatMap(({ loadedAt }) => (loadedAt === null ? [] : [loadedAt]));
    return times.length ? texts.list.updatedAt(clock(new Date(Math.min(...times)))) : '';
  });
  return (
    <div class={classes('list-title', () => !isSearch() && 'only-desktop')}>
      <h2 class="truncate">{heading}</h2>
      <span class="muted small grow truncate" aria-live={() => (isSearch() ? 'polite' : undefined)}>
        {note}
      </span>
      <IconButton class="only-desktop" icon="refresh" label={texts.list.refresh} onClick={onRefresh} />
    </div>
  );
}

function FolderTools({ folder, onEmpty, onRename, onDelete }: {
  folder: Live<Folder | undefined>;
  onEmpty: (folder: Folder) => void;
  onRename: (folder: Folder) => void;
  onDelete: (folder: Folder) => void;
}) {
  const { folder: words } = useText();
  const emptyLabel = derived(() => {
    const shown = folder();
    if (!shown?.messageCount) return null;
    if (shown.role === 'trash') return words.emptyTrash;
    return shown.role === 'spam' ? words.emptySpam : null;
  });
  const isOwn = derived(() => folder()?.role === null);
  const withFolder = (act: (folder: Folder) => void) => () => {
    const shown = folder();
    if (shown) act(shown);
  };
  return (
    <>
      <Show when={emptyLabel}>
        {(label) => (
          <div class="folder-tools">
            <LinkButton onClick={withFolder(onEmpty)}>{label}</LinkButton>
          </div>
        )}
      </Show>
      <Show when={isOwn}>
        {() => (
          <div class="folder-tools" role="group" aria-label={words.options}>
            <LinkButton onClick={withFolder(onRename)}>{words.rename}</LinkButton>
            <LinkButton onClick={withFolder(onDelete)}>{words.delete}</LinkButton>
          </div>
        )}
      </Show>
    </>
  );
}

function SearchHints() {
  const { search } = useText();
  return (
    <dl class="search-hint-list">
      {SEARCH_HINTS.map(([operator, hint]) => (
        <div>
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
  children: Child;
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
  const name = isFiltered ? 'filtered' : (folder?.role ?? (folder ? 'folder' : labelOfView(view) ? 'label' : view));
  const words = list.empty[name];
  const icon: IconName = view === FLAGGED ? 'star' : view === APPROVALS ? 'spark' : labelOfView(view) ? 'label' : 'inbox';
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

function EmptySearchReader() {
  const { search } = useText();
  return (
    <main class="reader">
      <Placeholder icon="search" title={search.pick} text={search.pickText} />
    </main>
  );
}

function EmptyReader() {
  const { reader } = useText();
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
