import { beforeEach, describe, expect, it, vi } from 'vitest';
import { LiveUpdates } from '../src/state/liveUpdates';
import { MailStore } from '../src/state/mail';
import type { ListQuery } from '../src/state/mail';
import type { Row } from '../src/state/rows';
import { openMock } from './mock';
import type { Bridge } from './mock';

let mock: Bridge;
let store: MailStore;
let inbox: ListQuery;

const box = () => mock.personal.id;
const rows = (query: ListQuery = inbox) => store.list(box(), query).rows;
const rowAbout = (subject: string) => rows().find((row) => row.latest.subject?.includes(subject)) as Row;

beforeEach(async () => {
  mock = await openMock();
  await mock.signIn('lan');
  store = new MailStore();
  await store.start();
  await store.loadFolders(box());
  inbox = { kind: 'folder', folderId: mock.personal.folder('inbox').id, filter: 'all' };
  store.showList(box(), inbox);
  await vi.waitFor(() => expect(rows()).not.toHaveLength(0));
});

describe('a list', () => {
  it('shows the first page and adds the next one', async () => {
    expect(rows()).toHaveLength(50);
    await store.loadMore(box(), inbox);
    expect(rows().length).toBeGreaterThan(50);
    expect(new Set(rows().map((row) => row.key)).size).toBe(rows().length);
    expect(store.list(box(), inbox).nextCursor).toBeNull();
  });

  it('takes in new mail when it follows the changes', async () => {
    mock.server.state.receive({ from: { address: 'new@example.com' }, subject: 'Brand new', text: 'Hello' });
    await store.sync(box());
    expect(rows()[0]?.latest.subject).toBe('Brand new');
  });

  it('keeps every row a person has scrolled to when new mail arrives', async () => {
    const receive = (subject: string) => mock.server.state.receive({ from: { address: 'new@example.com' }, subject, text: 'Hello' });
    for (let count = 0; count < 260; count += 1) receive(`Letter ${count}`);
    await store.sync(box());
    while (store.list(box(), inbox).nextCursor) await store.loadMore(box(), inbox);
    const before = rows();
    expect(before.length).toBeGreaterThan(260);
    receive('The latest');
    await store.sync(box());
    expect(rows()[0]?.latest.subject).toBe('The latest');
    expect(rows().slice(1, before.length)).toEqual(before.slice(0, -1));
    expect(rows()[1]).toBe(before[0]);
  });

  it('shows only unread mail when asked, and keeps the open one after it was read', async () => {
    const unread: ListQuery = { ...inbox, filter: 'unread' } as ListQuery;
    store.showList(box(), unread);
    await vi.waitFor(() => expect(rows(unread).length).toBeGreaterThan(1));
    const [first] = rows(unread) as [Row];
    store.setOpenRow(first.key);
    store.editRows([first], { isSeen: true });
    await store.sync(box());
    expect(rows(unread)[0]).toMatchObject({ key: first.key, unseenCount: 0 });
  });
});

describe('a change', () => {
  it('shows at once and reaches the server', async () => {
    const row = rowAbout('Wholesale');
    const unseen = () => store.folders(box())?.find(({ role }) => role === 'inbox')?.unseenCount ?? 0;
    const before = unseen();
    store.editRows([row], { moveToFolderId: mock.personal.folder('archive').id });
    expect(rowAbout('Wholesale')).toBeUndefined();
    expect(unseen()).toBe(before - 1);
    await vi.waitFor(() => expect(store.hasUnsentEdits()).toBe(false));
    expect(mock.personal.messages.find((each) => each.subject?.includes('Wholesale'))?.folderId).toBe(mock.personal.folder('archive').id);
  });

  it('can be undone after it was sent, back into the folders the mail came from', async () => {
    const row = rowAbout('Wholesale');
    const edit = store.editRows([row], { moveToFolderId: mock.personal.folder('trash').id });
    await vi.waitFor(() => expect(store.hasUnsentEdits()).toBe(false));
    await edit.undo();
    await store.sync(box());
    expect(rowAbout('Wholesale').folderId).toBe(mock.personal.folder('inbox').id);
  });

  it('waits while there is no connection and goes out afterwards', async () => {
    mock.isOffline = true;
    store.setOnline(false);
    const row = rowAbout('Wholesale');
    store.editRows([row], { isFlagged: true });
    expect(store.waitingEdits).toBe(1);
    expect(rowAbout('Wholesale').isFlagged).toBe(true);
    mock.isOffline = false;
    store.setOnline(true);
    await vi.waitFor(() => expect(store.hasUnsentEdits()).toBe(false));
    expect(mock.personal.messages.find((each) => each.subject?.includes('Wholesale'))?.isFlagged).toBe(true);
  });

  it('that never left can be undone without asking the server', async () => {
    store.setOnline(false);
    const edit = store.editRows([rowAbout('Wholesale')], { moveToFolderId: mock.personal.folder('trash').id });
    const asked = mock.asked.length;
    await edit.undo();
    expect(rowAbout('Wholesale')).toBeDefined();
    expect(mock.asked).toHaveLength(asked);
  });

  it('that the server refuses is taken back and explained', async () => {
    const refused = vi.fn();
    store.onEditRefused = refused;
    mock.personal.permission = 'read';
    store.editRows([rowAbout('Wholesale')], { moveToFolderId: mock.personal.folder('trash').id });
    await vi.waitFor(() => expect(refused).toHaveBeenCalledWith(expect.objectContaining({ reason: 'permission_missing' })));
    expect(rowAbout('Wholesale')).toBeDefined();
  });
});

describe('following the changes', () => {
  it('waits before it asks again when only the stream is refused', async () => {
    let streams = 0;
    class RefusedEvents extends EventTarget {
      constructor() {
        super();
        streams += 1;
        queueMicrotask(() => this.dispatchEvent(new Event('error')));
      }

      close(): void {}
    }
    vi.stubGlobal('EventSource', RefusedEvents);
    const updates = new LiveUpdates(store);
    const asked = mock.asked.length;
    updates.start();
    await vi.waitFor(() => expect(mock.asked.slice(asked)).toContain('GET me'));
    await new Promise((resolve) => setTimeout(resolve, 300));
    updates.stop();
    expect(streams).toBe(1);
  });
});

describe('a conversation', () => {
  it('is read oldest first and follows new answers', async () => {
    const { threadId, key } = rowAbout('Photos for the Lyon');
    store.setOpenRow(key);
    await store.loadThread(box(), threadId);
    const before = store.thread(box(), threadId).messages ?? [];
    expect(before.map(({ kind }) => kind)).toEqual(['received', 'sent', 'received']);
    mock.personal.add({ threadId, from: { address: 'sophie@atelier-lyon.example' }, subject: 'Re: Photos', text: 'One more' });
    await store.sync(box());
    expect(store.thread(box(), threadId).messages).toHaveLength(before.length + 1);
  });

  it('that is gone says so', async () => {
    await store.loadThread(box(), 'f'.repeat(32));
    expect(store.thread(box(), 'f'.repeat(32)).error).toMatchObject({ status: 404 });
  });
});
