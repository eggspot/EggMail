import { beforeEach, describe, expect, it, vi } from 'vitest';
import { useAsCleanRoom } from '../src/lib/cleanRoom';
import { MailStore } from '../src/state/mail';
import { OpenDraft } from '../src/state/openDraft';
import type { DraftStart } from '../src/state/openDraft';
import { createApp } from '../src/state/app';
import { Outbox } from '../src/state/outbox';
import { Personal } from '../src/state/personal';
import { startFromDraft } from '../src/state/drafting';
import { mail } from '../src/api/mail';
import { openMock } from './mock';
import type { Bridge } from './mock';

const MINH = { name: 'Minh', address: 'minh@example.com', isValid: true };

let mock: Bridge;
let store: MailStore;

beforeEach(async () => {
  mock = await openMock();
  await mock.signIn('lan');
  store = new MailStore();
  await store.start();
});

function draftOf(change: Partial<DraftStart['fields']> = {}, html = '<div>Hello</div>'): OpenDraft {
  const fields = { from: mock.personal.address, to: [MINH], cc: [], bcc: [], subject: 'Offer', ...change };
  return new OpenDraft({ mailboxId: mock.personal.id, fields, html });
}

const drafts = () => mock.personal.messages.filter((message) => message.isDraft && message.subject?.startsWith('Offer'));
const sent = () => mock.personal.messages.filter((message) => message.folderId === mock.personal.folder('sent').id && message.subject === 'Offer');

describe('a draft', () => {
  it('is saved a moment after the last change, and again under its new id', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const draft = draftOf();
    draft.touch();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(draft.saveState).toBe('unsaved');
    await vi.advanceTimersByTimeAsync(1_100);
    vi.useRealTimers();
    await vi.waitFor(() => expect(draft.saveState).toBe('saved'));
    const firstId = draft.draftId;
    draft.setFields({ subject: 'Offer 2' });
    await draft.save();
    expect(draft.draftId).not.toBe(firstId);
    expect(drafts().map(({ subject }) => subject)).toEqual(['Offer 2']);
  });

  it('keeps its files when it is saved again', async () => {
    const draft = draftOf();
    draft.addFile(new File(['prices'], 'prices.txt', { type: 'text/plain' }));
    const { contentId } = draft.addInlineImage(new Blob(['png'], { type: 'image/png' }), 'logo.png');
    draft.readHtml = () => `<div>Hello<img src="blob:x" data-cid="${contentId}"></div>`;
    await draft.settled();
    draft.touch();
    await draft.save();
    const [saved] = drafts();
    expect(saved?.html).toContain(`<img src="cid:${contentId}">`);
    expect(saved?.files.map((file) => [file.fileName, file.contentId])).toEqual([
      ['prices.txt', null],
      ['logo.png', contentId],
    ]);
  });

  it('keeps an image that was cut, missed by a save, and put back', async () => {
    const draft = draftOf();
    const { contentId } = draft.addInlineImage(new Blob(['png'], { type: 'image/png' }), 'logo.png');
    const withImage = `<div>Hello<img src="blob:x" data-cid="${contentId}"></div>`;
    draft.readHtml = () => withImage;
    await draft.settled();
    draft.readHtml = () => '<div>Hello</div>';
    for (let save = 0; save < 2; save += 1) {
      draft.touch();
      await draft.save();
    }
    expect(drafts()[0]?.files).toEqual([]);
    draft.readHtml = () => withImage;
    draft.touch();
    await draft.settled();
    expect(draft.saveState).toBe('saved');
    expect(drafts()[0]?.files.map((file) => file.contentId)).toEqual([contentId]);
  });

  it('opens again as it was left, unfinished recipients too', async () => {
    const draft = draftOf({ to: [MINH, { address: 'half@', isValid: false }] });
    draft.touch();
    await draft.close();
    const saved = await mail.message(mock.personal.id, draft.draftId ?? '');
    const [box] = store.mailboxes;
    if (!box) throw new Error('There is no mailbox.');
    const start = await startFromDraft(box, saved, null);
    expect(start.fields.to).toEqual([MINH, { address: 'half@', isValid: false }]);
    expect(start.html).toContain('Hello');
  });

  it('that was never touched is not saved', async () => {
    const draft = draftOf({ to: [], subject: '' });
    await draft.close();
    expect(draft.draftId).toBeNull();
    expect(mock.asked.filter((call) => call.includes('drafts'))).toEqual([]);
  });

  it('that somebody else deleted is written anew', async () => {
    const draft = draftOf();
    draft.touch();
    await draft.save();
    const [saved] = drafts();
    if (saved) mock.personal.remove(saved);
    draft.touch();
    await draft.save();
    expect(draft.saveState).toBe('failed');
    await draft.save();
    expect(draft.saveState).toBe('saved');
    expect(drafts()).toHaveLength(1);
  });

  it('is deleted on the server when it is discarded', async () => {
    const draft = draftOf();
    draft.touch();
    await draft.save();
    await draft.discard();
    expect(drafts()).toEqual([]);
  });

  it('can move to another mailbox with its files', async () => {
    const draft = draftOf();
    draft.addFile(new File(['prices'], 'prices.txt', { type: 'text/plain' }));
    await draft.settled();
    await draft.moveTo(mock.support.id, mock.support.address);
    await draft.settled();
    expect(drafts()).toEqual([]);
    const [moved] = mock.support.messages.filter((message) => message.isDraft);
    expect(moved?.files.map(({ fileName }) => fileName)).toEqual(['prices.txt']);
  });
});

describe('sending', () => {
  it('waits a few seconds so that it can be taken back', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    const outbox = new Outbox(store, new Personal());
    const draft = draftOf();
    const { key } = outbox.add(draft);
    await vi.advanceTimersByTimeAsync(4_000);
    expect(outbox.takeBack(key)).toBe(draft);
    await vi.advanceTimersByTimeAsync(10_000);
    vi.useRealTimers();
    expect(outbox.items).toEqual([]);
    expect(sent()).toEqual([]);
  });

  it('hands the message over and deletes its draft', async () => {
    const outbox = new Outbox(store, new Personal());
    const draft = draftOf();
    draft.touch();
    await draft.save();
    outbox.retry(outbox.add(draft).key);
    await vi.waitFor(() => expect(outbox.items).toEqual([]));
    expect(sent()).toHaveLength(1);
    expect(sent()[0]?.to).toEqual([{ name: 'Minh', address: MINH.address }]);
    expect(drafts()).toEqual([]);
  });

  it('gives the same draft back when it is opened again before it went out', async () => {
    const { composing, outbox } = createApp();
    const [box] = store.mailboxes;
    if (!box) throw new Error('There is no mailbox.');
    const draft = draftOf();
    draft.touch();
    await draft.save();
    composing.show(draft);
    composing.send();
    expect(outbox.items).toHaveLength(1);
    await composing.openDraft(box, draft.draftId ?? '');
    expect(composing.draft).toBe(draft);
    expect(outbox.items).toEqual([]);
  });

  it('waits for a connection and then sends once', async () => {
    const outbox = new Outbox(store, new Personal());
    store.onReachable = () => outbox.sendWaiting();
    mock.isOffline = true;
    outbox.retry(outbox.add(draftOf()).key);
    await vi.waitFor(() => expect(outbox.items[0]?.state).toBe('waiting'));
    mock.isOffline = false;
    store.setOnline(true);
    await vi.waitFor(() => expect(outbox.items).toEqual([]));
    expect(sent()).toHaveLength(1);
  });

  it('keeps a refused message with the reason', async () => {
    const outbox = new Outbox(store, new Personal());
    const failed = vi.fn();
    outbox.onFailed = failed;
    const draft = draftOf();
    draft.touch();
    await draft.save();
    mock.personal.permission = 'read';
    outbox.retry(outbox.add(draft).key);
    await vi.waitFor(() => expect(failed).toHaveBeenCalled());
    expect(outbox.items[0]).toMatchObject({ state: 'failed', error: { reason: 'permission_missing' } });
  });

  it('approves the draft of an AI as the person left it', async () => {
    useAsCleanRoom(window);
    const [approval] = mock.personal.approvals;
    const [box] = store.mailboxes;
    if (!approval || !box) throw new Error('Nothing waits for approval.');
    const start = await startFromDraft(box, await mail.message(box.id, approval.draftId), approval.id);
    const draft = new OpenDraft(start);
    draft.setFields({ subject: 'Shipping to Osaka' });
    const outbox = new Outbox(store, new Personal());
    outbox.retry(outbox.add(draft).key);
    await vi.waitFor(() => expect(outbox.items).toEqual([]));
    expect(mock.personal.approvals).toEqual([]);
    expect(mock.personal.messages.some((each) => each.subject === 'Shipping to Osaka' && !each.isDraft)).toBe(true);
  });
});
