import { kept as unchangedKept } from 'eggmail-ui';
import { ApiError, isAbort, isNetworkError, mail } from '../api/mail';
import type {
  Approval,
  ChangedMessage,
  Folder,
  Mailbox,
  MailChange,
  Message,
  MessageSummary,
  SearchQuery,
  Target,
} from '../api/types';
import { Observable } from '../lib/observable';
import { folderWithRole, grouped } from '../lib/shapes';
import {
  editedFolders,
  editedMessages,
  editedRow,
  rowOfConversation,
  rowsOfDrafts,
  rowsOfMessages,
  unseenDeltaOf,
} from './rows';
import type { KeywordChange, MailEdit, Row } from './rows';

const PAGE = 50;
const LARGEST_PAGE = 200;
const KEPT_LISTS = 24;
const KEPT_THREADS = 60;
const KEPT_MESSAGES = 150;

export type ListFilter = 'all' | 'unread' | 'flagged' | 'attachments';

export type ListQuery =
  | { kind: 'folder'; folderId: string; filter: ListFilter }
  | { kind: 'drafts'; folderId: string }
  | { kind: 'flagged' }
  | { kind: 'label'; keyword: string }
  | { kind: 'search'; query: SearchQuery };

export interface MailList {
  rows: Row[];
  nextCursor: string | null;
  isLoading: boolean;
  isLoadingMore: boolean;
  error: unknown;
  loadedAt: number | null;
}

export interface Thread {
  messages: MessageSummary[] | null;
  error: unknown;
}

export interface OpenedMessage {
  message: Message | null;
  error: unknown;
}

interface RowPage {
  rows: Row[];
  nextCursor: string | null;
}

interface KeptList {
  mailboxId: string;
  query: ListQuery;
  raw: MailList;
  isAskedAgain: boolean;
  loading: AbortController | null;
}

interface KeptThread extends Thread {
  mailboxId: string;
  threadId: string;
  folderId: string | undefined;
}

type EditState = 'waiting' | 'sending';

interface PendingEdit extends MailEdit {
  target: Target;
  state: EditState;
  done: Promise<ChangedMessage[] | null>;
  finish: (changed: ChangedMessage[] | null) => void;
}

export interface EditHandle {
  undo: () => Promise<void>;
}

const EMPTY_LIST: MailList = {
  rows: [],
  nextCursor: null,
  isLoading: true,
  isLoadingMore: false,
  error: undefined,
  loadedAt: null,
};
const EMPTY_THREAD: Thread = { messages: null, error: undefined };
const EMPTY_MESSAGE: OpenedMessage = { message: null, error: undefined };

export function listKey(mailboxId: string, query: ListQuery): string {
  return JSON.stringify([mailboxId, query]);
}

export class MailStore extends Observable {
  mailboxes: Mailbox[] = [];
  isOnline = true;

  private readonly approvalsOf = new Map<string, Approval[]>();
  private readonly foldersOf = new Map<string, Folder[]>();
  private readonly since = new Map<string, number>();
  private readonly lists = new Map<string, KeptList>();
  private readonly threads = new Map<string, KeptThread>();
  private readonly messages = new Map<string, OpenedMessage>();
  private readonly shown = new Set<string>();
  private readonly syncs = new Map<string, Promise<void>>();
  private edits: PendingEdit[] = [];
  private commits = 0;
  private openRow: string | null = null;
  private folderCache = new Map<string, { raw: Folder[]; edits: PendingEdit[]; folders: Folder[] }>();

  onEditRefused: (error: unknown) => void = () => undefined;
  onReachable: () => void = () => undefined;
  onSynced: (mailboxId: string) => void = () => undefined;

  async start(): Promise<void> {
    this.setMailboxes(await mail.mailboxes());
  }

  private setMailboxes(mailboxes: Mailbox[]): void {
    this.mailboxes = unchangedKept(this.mailboxes, mailboxes);
    for (const mailbox of mailboxes) {
      if (!this.since.has(mailbox.id)) this.since.set(mailbox.id, mailbox.changeSequence);
    }
    this.changed();
  }

  async reloadMailboxes(): Promise<void> {
    await this.reach(async () => this.setMailboxes(await mail.mailboxes()));
  }

  mailbox(id: string): Mailbox | undefined {
    return this.mailboxes.find((mailbox) => mailbox.id === id);
  }

  folders(mailboxId: string): Folder[] | undefined {
    const raw = this.foldersOf.get(mailboxId);
    if (!raw) return undefined;
    const known = this.folderCache.get(mailboxId);
    if (known && known.raw === raw && known.edits === this.edits) return known.folders;
    const edits = this.edits.filter((edit) => edit.mailboxId === mailboxId);
    const folders = edits.reduce(editedFolders, raw);
    this.folderCache.set(mailboxId, { raw, edits: this.edits, folders });
    return folders;
  }

  get waitingEdits(): number {
    return this.edits.filter((edit) => edit.state === 'waiting').length;
  }

  async loadFolders(mailboxId: string): Promise<void> {
    await this.reach(async () => this.setFolders(mailboxId, await mail.folders(mailboxId)));
  }

  private setFolders(mailboxId: string, folders: Folder[]): void {
    this.foldersOf.set(mailboxId, unchangedKept(this.foldersOf.get(mailboxId), folders));
    const unseenCount = folderWithRole(folders, 'inbox')?.unseenCount;
    this.mailboxes = this.mailboxes.map((mailbox) =>
      mailbox.id === mailboxId && unseenCount !== undefined && mailbox.unseenCount !== unseenCount
        ? { ...mailbox, unseenCount }
        : mailbox,
    );
    this.changed();
  }

  approvals(mailboxId: string): Approval[] | undefined {
    return this.approvalsOf.get(mailboxId);
  }

  async refreshApprovals(mailboxId: string): Promise<void> {
    await this.reach(async () => {
      this.approvalsOf.set(mailboxId, await mail.approvals(mailboxId));
      this.changed();
    }).catch(() => undefined);
  }

  forgetApproval(mailboxId: string, approvalId: string): void {
    const kept = this.approvalsOf.get(mailboxId)?.filter((approval) => approval.id !== approvalId);
    if (kept) this.approvalsOf.set(mailboxId, kept);
    this.changed();
  }

  list(mailboxId: string, query: ListQuery): MailList {
    const kept = this.lists.get(listKey(mailboxId, query));
    if (!kept) return EMPTY_LIST;
    const edits = this.edits.filter((edit) => edit.mailboxId === mailboxId);
    if (!edits.length) return kept.raw;
    return { ...kept.raw, rows: edits.reduce((rows, edit) => this.edited(kept, rows, edit), kept.raw.rows) };
  }

  private edited(list: KeptList, rows: Row[], edit: MailEdit): Row[] {
    const isOfOneFolder = list.query.kind === 'folder' || list.query.kind === 'drafts';
    const folders = this.foldersOf.get(list.mailboxId) ?? [];
    const discarded = new Set(folders.filter(({ role }) => role === 'trash' || role === 'spam').map(({ id }) => id));
    return rows.map((row) => editedRow(row, edit, isOfOneFolder, discarded)).filter((row) => row !== null);
  }

  showList(mailboxId: string, query: ListQuery): () => void {
    const key = listKey(mailboxId, query);
    const kept = this.lists.get(key) ?? { mailboxId, query, raw: EMPTY_LIST, isAskedAgain: false, loading: null };
    this.lists.delete(key);
    this.lists.set(key, kept);
    this.shown.add(key);
    this.forgetOldLists();
    void this.loadList(key);
    return () => {
      this.shown.delete(key);
      if (kept.query.kind === 'search') kept.loading?.abort();
      if (kept.query.kind === 'search' || kept.raw.rows.length > LARGEST_PAGE) this.lists.delete(key);
    };
  }

  private forgetOldLists(): void {
    for (const key of this.lists.keys()) {
      if (this.lists.size <= KEPT_LISTS) return;
      if (!this.shown.has(key)) this.lists.delete(key);
    }
  }

  async reloadList(mailboxId: string, query: ListQuery): Promise<void> {
    await this.sync(mailboxId);
    await this.loadList(listKey(mailboxId, query));
  }

  private async loadList(key: string): Promise<void> {
    const kept = this.lists.get(key);
    if (!kept) return;
    if (kept.loading) {
      kept.isAskedAgain = true;
      return;
    }
    const loading = new AbortController();
    kept.loading = loading;
    this.replaceList(kept, { isLoading: true });
    try {
      do {
        kept.isAskedAgain = false;
        const commits = this.commits;
        const page = await this.reach(() => this.everyLoadedRow(kept, loading.signal));
        if (commits !== this.commits) kept.isAskedAgain = true;
        else {
          const rows = unchangedKept(kept.raw.rows, this.withOpenRow(kept, page.rows));
          this.replaceList(kept, { rows, nextCursor: page.nextCursor, error: undefined, loadedAt: Date.now() });
        }
      } while (kept.isAskedAgain);
    } catch (error) {
      if (!isAbort(error)) this.replaceList(kept, { error });
    } finally {
      kept.loading = null;
      this.replaceList(kept, { isLoading: false });
    }
  }

  private async everyLoadedRow(kept: KeptList, signal: AbortSignal): Promise<RowPage> {
    let missing = Math.max(PAGE, Math.ceil(kept.raw.rows.length / PAGE) * PAGE);
    let nextCursor: string | null = null;
    const rows = new Map<string, Row>();
    do {
      const page: RowPage = await this.page(kept, Math.min(LARGEST_PAGE, missing), nextCursor, signal);
      for (const row of page.rows) if (!rows.has(row.key)) rows.set(row.key, row);
      nextCursor = page.nextCursor;
      missing -= LARGEST_PAGE;
    } while (nextCursor && missing > 0);
    return { rows: [...rows.values()], nextCursor };
  }

  private withOpenRow(kept: KeptList, rows: Row[]): Row[] {
    if (kept.query.kind !== 'folder' || kept.query.filter !== 'unread' || !this.openRow) return rows;
    const position = kept.raw.rows.findIndex((row) => row.key === this.openRow);
    const open = kept.raw.rows[position];
    if (!open || rows.some((row) => row.key === open.key)) return rows;
    return rows.toSpliced(Math.min(position, rows.length), 0, open);
  }

  async loadMore(mailboxId: string, query: ListQuery): Promise<void> {
    const kept = this.lists.get(listKey(mailboxId, query));
    const cursor = kept?.raw.nextCursor;
    if (!kept || !cursor || kept.raw.isLoadingMore || kept.raw.isLoading) return;
    this.replaceList(kept, { isLoadingMore: true, error: undefined });
    try {
      const page = await this.reach(() => this.page(kept, PAGE, cursor));
      if (kept.raw.nextCursor === cursor) {
        const known = new Set(kept.raw.rows.map((row) => row.key));
        const rows = [...kept.raw.rows, ...page.rows.filter((row) => !known.has(row.key))];
        this.replaceList(kept, { rows, nextCursor: page.nextCursor });
      }
    } catch (error) {
      this.replaceList(kept, { error });
    } finally {
      this.replaceList(kept, { isLoadingMore: false });
    }
  }

  private async page(
    { mailboxId, query }: KeptList,
    limit: number,
    cursor: string | null,
    signal?: AbortSignal,
  ): Promise<RowPage> {
    if (query.kind === 'folder' && query.filter === 'all') {
      const page = await mail.threads(mailboxId, query.folderId, limit, cursor, signal);
      return { rows: page.items.map((item) => rowOfConversation(mailboxId, item)), nextCursor: page.next_cursor };
    }
    const page = await mail.messages(mailboxId, searchOf(query), limit, cursor, signal);
    const rowsOf = query.kind === 'drafts' ? rowsOfDrafts : rowsOfMessages;
    return { rows: rowsOf(mailboxId, page.items), nextCursor: page.next_cursor };
  }

  private replaceList(kept: KeptList, change: Partial<MailList>): void {
    kept.raw = { ...kept.raw, ...change };
    this.changed();
  }

  setOpenRow(key: string | null): void {
    this.openRow = key;
  }

  thread(mailboxId: string, threadId: string): Thread {
    const kept = this.threads.get(`${mailboxId}/${threadId}`);
    if (!kept?.messages) return kept ?? EMPTY_THREAD;
    const messages = this.edits.filter((edit) => edit.mailboxId === mailboxId).reduce(editedMessages, kept.messages);
    return messages === kept.messages ? kept : { ...kept, messages };
  }

  async loadThread(mailboxId: string, threadId: string, folderId?: string): Promise<void> {
    const key = `${mailboxId}/${threadId}`;
    const known = this.threads.get(key);
    const messages = known && known.folderId === folderId ? known.messages : null;
    this.keepThread(key, { mailboxId, threadId, folderId, messages, error: undefined });
    this.changed();
    try {
      let commits;
      let answer;
      do {
        commits = this.commits;
        answer = await this.reach(() => mail.thread(mailboxId, threadId, folderId));
      } while (commits !== this.commits);
      if (this.threads.get(key)?.folderId !== folderId) return;
      const shown = unchangedKept(this.threads.get(key)?.messages, answer.messages);
      this.threads.set(key, { mailboxId, threadId, folderId, messages: shown, error: undefined });
    } catch (error) {
      const kept = this.threads.get(key);
      const isGone = error instanceof ApiError && error.status === 404;
      if (kept && (isGone || !kept.messages)) this.threads.set(key, { ...kept, messages: null, error });
    }
    this.changed();
  }

  private keepThread(key: string, thread: KeptThread): void {
    this.threads.delete(key);
    this.threads.set(key, thread);
    for (const [other, { threadId }] of this.threads) {
      if (this.threads.size <= KEPT_THREADS) return;
      if (other !== key && !this.openRow?.endsWith(`/${threadId}`)) this.threads.delete(other);
    }
  }

  message(messageId: string): OpenedMessage {
    return this.messages.get(messageId) ?? EMPTY_MESSAGE;
  }

  async loadMessage(mailboxId: string, messageId: string): Promise<Message | null> {
    const known = this.messages.get(messageId);
    if (known?.error) this.messages.set(messageId, { ...known, error: undefined });
    try {
      const message = await this.reach(() => mail.message(mailboxId, messageId));
      this.messages.delete(messageId);
      this.messages.set(messageId, { message, error: undefined });
      for (const id of this.messages.keys()) {
        if (this.messages.size <= KEPT_MESSAGES) break;
        this.messages.delete(id);
      }
      return message;
    } catch (error) {
      if (!known?.message) this.messages.set(messageId, { message: null, error });
      return known?.message ?? null;
    } finally {
      this.changed();
    }
  }

  editRows(rows: Row[], change: MailChange, isRemoval = false, keywords?: KeywordChange): EditHandle {
    const groups = grouped(rows, (row) => `${row.mailboxId}/${rowIsDraft(row) ? 'drafts' : row.folderId}`);
    const edits = [...groups.values()].map((group) => this.editGroup(group, change, isRemoval, keywords));
    return { undo: () => this.undo(edits) };
  }

  private editGroup(rows: Row[], change: MailChange, isRemoval: boolean, keywords?: KeywordChange): PendingEdit {
    const [first] = rows as [Row, ...Row[]];
    const threadIds = rows.map((row) => row.threadId);
    const messageIds = rowIsDraft(first) ? rows.flatMap((row) => row.messageIds ?? []) : null;
    const target = messageIds ? { messageIds } : { threads: { folderId: first.folderId, ids: threadIds } };
    const unseenDelta = unseenDeltaOf(rows, change, isRemoval);
    const folderId = messageIds ? null : first.folderId;
    const edit = { mailboxId: first.mailboxId, folderId, threadIds, messageIds, change, isRemoval, unseenDelta, keywords };
    return this.add(edit, target);
  }

  editMessages(mailboxId: string, messages: MessageSummary[], change: MailChange, isRemoval = false): EditHandle {
    const messageIds = messages.map((message) => message.id);
    const threadIds = [...new Set(messages.map((message) => message.threadId))];
    const rows = rowsOfMessages(mailboxId, messages);
    const unseenDelta = unseenDeltaOf(rows, change, isRemoval);
    const edit = { mailboxId, folderId: null, threadIds, messageIds, change, isRemoval, unseenDelta };
    const pending = this.add(edit, { messageIds });
    return { undo: () => this.undo([pending]) };
  }

  private add(edit: MailEdit, target: Target): PendingEdit {
    let finish: PendingEdit['finish'] = () => undefined;
    const done = new Promise<ChangedMessage[] | null>((resolve) => (finish = resolve));
    const pending: PendingEdit = { ...edit, target, state: 'waiting', done, finish };
    this.edits = [...this.edits, pending];
    this.changed();
    if (this.isOnline) void this.send(pending);
    return pending;
  }

  private async send(edit: PendingEdit): Promise<void> {
    if (edit.state === 'sending' || !this.edits.includes(edit)) return;
    edit.state = 'sending';
    try {
      const changed = await this.reach(() => this.carryOut(edit));
      this.commit(edit);
      edit.finish(changed);
      void this.sync(edit.mailboxId);
    } catch (error) {
      if (isNetworkError(error)) {
        edit.state = 'waiting';
        this.changed();
        return;
      }
      this.drop(edit);
      this.onEditRefused(error);
      void this.sync(edit.mailboxId);
    }
  }

  private async carryOut(edit: PendingEdit): Promise<ChangedMessage[]> {
    if (!edit.isRemoval) return mail.update(edit.mailboxId, edit.target, edit.change);
    await mail.remove(edit.mailboxId, edit.target);
    return [];
  }

  private commit(edit: PendingEdit): void {
    for (const kept of this.lists.values()) {
      if (kept.mailboxId === edit.mailboxId) kept.raw = { ...kept.raw, rows: this.edited(kept, kept.raw.rows, edit) };
    }
    for (const [key, thread] of this.threads) {
      if (thread.mailboxId !== edit.mailboxId || !thread.messages) continue;
      this.threads.set(key, { ...thread, messages: editedMessages(thread.messages, edit) });
    }
    const folders = this.foldersOf.get(edit.mailboxId);
    if (folders) this.foldersOf.set(edit.mailboxId, editedFolders(folders, edit));
    this.edits = this.edits.filter((other) => other !== edit);
    this.commits += 1;
    this.changed();
  }

  private drop(edit: PendingEdit): void {
    this.edits = this.edits.filter((other) => other !== edit);
    edit.finish(null);
    this.changed();
  }

  private async undo(edits: PendingEdit[]): Promise<void> {
    await Promise.all(edits.map((edit) => this.undoOne(edit)));
  }

  private async undoOne(edit: PendingEdit): Promise<void> {
    if (edit.state === 'waiting') return this.drop(edit);
    const changed = await edit.done;
    if (!changed) return;
    const byFolder = grouped(changed, (message) => message.previousFolderId);
    for (const [folderId, messages] of byFolder) {
      const messageIds = messages.map((message) => message.id);
      const threadIds = [...new Set(messages.map((message) => message.threadId))];
      const change = { moveToFolderId: folderId };
      const { mailboxId } = edit;
      const back = { mailboxId, folderId: null, threadIds, messageIds, change, isRemoval: false, unseenDelta: {} };
      await this.add(back, { messageIds }).done;
    }
  }

  sync(mailboxId: string): Promise<void> {
    const running = this.syncs.get(mailboxId);
    const next = (running ?? Promise.resolve()).then(() => this.syncOnce(mailboxId)).catch(() => undefined);
    this.syncs.set(mailboxId, next);
    void next.then(() => {
      if (this.syncs.get(mailboxId) === next) this.syncs.delete(mailboxId);
    });
    return next;
  }

  private async syncOnce(mailboxId: string): Promise<void> {
    await Promise.all(this.edits.filter((edit) => edit.state === 'sending').map((edit) => edit.done));
    const touchedThreads = new Set<string>();
    let hasMore = true;
    let isDifferent = false;
    while (hasMore) {
      const since = this.since.get(mailboxId) ?? 0;
      const changes = await this.reach(() => mail.changes(mailboxId, since));
      this.since.set(mailboxId, Math.max(since, changes.nextSince));
      this.setFolders(mailboxId, changes.folders);
      isDifferent ||= changes.needsResync || changes.messages.length > 0 || changes.removals.length > 0;
      for (const message of changes.messages) touchedThreads.add(message.threadId);
      if (changes.removals.length || changes.needsResync) this.touchThreadsWith(mailboxId, touchedThreads, changes);
      hasMore = changes.hasMore;
    }
    if (!isDifferent) return;
    void this.refreshApprovals(mailboxId);
    this.onSynced(mailboxId);
    const lists = [...this.shown].filter((key) => this.lists.get(key)?.mailboxId === mailboxId);
    const threads = [...this.threads.values()].filter(
      (thread) => thread.mailboxId === mailboxId && touchedThreads.has(thread.threadId),
    );
    for (const thread of threads) if (!this.isOpen(thread)) this.threads.delete(`${mailboxId}/${thread.threadId}`);
    const open = threads.filter((thread) => this.isOpen(thread));
    await Promise.all([
      ...lists.map((key) => this.loadList(key)),
      ...open.map((thread) => this.loadThread(mailboxId, thread.threadId, thread.folderId)),
    ]);
  }

  private touchThreadsWith(
    mailboxId: string,
    touched: Set<string>,
    changes: { needsResync: boolean; removals: { messageId: string }[] },
  ): void {
    const removed = new Set(changes.removals.map((removal) => removal.messageId));
    for (const thread of this.threads.values()) {
      const isTouched = changes.needsResync || thread.messages?.some((message) => removed.has(message.id));
      if (thread.mailboxId === mailboxId && isTouched) touched.add(thread.threadId);
    }
  }

  private isOpen(thread: KeptThread): boolean {
    return this.openRow?.endsWith(`/${thread.threadId}`) ?? false;
  }

  isBehind(mailboxId: string, changeSequence: number): boolean {
    return changeSequence > (this.since.get(mailboxId) ?? 0);
  }

  private async reach<T>(call: () => Promise<T>): Promise<T> {
    try {
      const answer = await call();
      this.setOnline(true);
      return answer;
    } catch (error) {
      if (isNetworkError(error)) this.setOnline(false);
      else if (error instanceof ApiError) this.setOnline(true);
      throw error;
    }
  }

  setOnline(isOnline: boolean): void {
    if (this.isOnline === isOnline) return;
    this.isOnline = isOnline;
    this.changed();
    if (isOnline) void this.catchUp();
  }

  private async catchUp(): Promise<void> {
    this.onReachable();
    for (const edit of this.edits) await this.send(edit);
    await Promise.all(this.mailboxes.map((mailbox) => this.sync(mailbox.id)));
    for (const key of this.shown) if (this.lists.get(key)?.raw.error) void this.loadList(key);
  }

  hasUnsentEdits(): boolean {
    return this.edits.length > 0;
  }
}

function rowIsDraft(row: Row): boolean {
  return row.latest.isDraft && row.key === row.latest.id;
}

function searchOf(query: ListQuery): SearchQuery {
  switch (query.kind) {
    case 'drafts':
      return { folderId: query.folderId };
    case 'flagged':
      return { flagged: true };
    case 'label':
      return { label: query.keyword };
    case 'search':
      return query.query;
    case 'folder':
      return {
        folderId: query.folderId,
        ...(query.filter === 'unread' ? { seen: false } : {}),
        ...(query.filter === 'flagged' ? { flagged: true } : {}),
        ...(query.filter === 'attachments' ? { attachment: true } : {}),
      };
  }
}
