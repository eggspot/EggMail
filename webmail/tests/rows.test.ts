import { describe, expect, it } from 'vitest';
import { editedFolders, editedMessages, editedRow, rowOfConversation, rowsOfDrafts, rowsOfMessages, unseenDeltaOf } from '../src/state/rows';
import type { MailEdit, Row } from '../src/state/rows';
import { conversation, folder, summary } from './samples';

const BOX = 'box';
const nothingDiscarded = new Set<string>();

function edit(row: Row, change: Partial<MailEdit>): MailEdit {
  const { mailboxId, folderId, threadId } = row;
  return { mailboxId, folderId, threadIds: [threadId], messageIds: null, change: {}, isRemoval: false, unseenDelta: {}, ...change };
}

describe('rows of messages', () => {
  it('put the messages of a conversation in one folder together', () => {
    const rows = rowsOfMessages(BOX, [
      summary({ id: '1', isSeen: false }),
      summary({ id: '2', folderId: 'other' }),
      summary({ id: '3', attachmentCount: 2 }),
    ]);
    expect(rows.map(({ messageIds }) => messageIds)).toEqual([['1', '3'], ['2']]);
    expect(rows[0]).toMatchObject({ messageCount: 2, unseenCount: 1, hasAttachment: true });
  });

  it('show each draft by itself', () => {
    const rows = rowsOfDrafts(BOX, [summary({ id: '1', isDraft: true }), summary({ id: '2', isDraft: true })]);
    expect(rows.map(({ key }) => key)).toEqual(['1', '2']);
  });
});

describe('a change that the server has not confirmed yet', () => {
  const row = rowOfConversation(BOX, conversation({ messageCount: 4, folderMessageCount: 3, unseenCount: 2 }));

  it('marks a conversation as read and unread', () => {
    expect(editedRow(row, edit(row, { change: { isSeen: true } }), true, nothingDiscarded)?.unseenCount).toBe(0);
    expect(editedRow(row, edit(row, { change: { isSeen: false } }), true, nothingDiscarded)?.unseenCount).toBe(3);
  });

  it('takes a moved conversation off the list of its folder', () => {
    expect(editedRow(row, edit(row, { change: { moveToFolderId: 'archive' } }), true, nothingDiscarded)).toBeNull();
  });

  it('keeps a moved conversation in a list of many folders, unless it goes to Trash', () => {
    const moved = edit(row, { change: { moveToFolderId: 'archive' } });
    expect(editedRow(row, moved, false, nothingDiscarded)?.folderId).toBe('archive');
    expect(editedRow(row, moved, false, new Set(['archive']))).toBeNull();
  });

  it('takes a conversation off the list with its last message in the folder, whatever it holds elsewhere', () => {
    const removal = edit(row, { messageIds: ['1', '2', '3'], isRemoval: true });
    expect(editedRow(row, removal, true, nothingDiscarded)).toBeNull();
    const smaller = editedRow(row, { ...removal, messageIds: ['1'] }, true, nothingDiscarded);
    expect(smaller).toMatchObject({ messageCount: 3, folderMessageCount: 2 });
  });

  it('takes single messages out of a conversation', () => {
    const [messages] = rowsOfMessages(BOX, [summary({ id: '1' }), summary({ id: '2' })]);
    const removal = edit(messages as Row, { messageIds: ['1'], isRemoval: true });
    expect(editedRow(messages as Row, removal, true, nothingDiscarded)?.messageIds).toEqual(['2']);
  });

  it('leaves other conversations and mailboxes alone', () => {
    const other = { ...row, mailboxId: 'other' };
    expect(editedRow(other, edit(row, { isRemoval: true }), true, nothingDiscarded)).toBe(other);
    expect(editedRow(row, edit(row, { threadIds: ['x'], isRemoval: true }), true, nothingDiscarded)).toBe(row);
  });

  it('changes the open conversation too', () => {
    const messages = [summary({ id: '1' }), summary({ id: '2', folderId: 'sent' })];
    const [first, second] = editedMessages(messages, edit(row, { change: { isFlagged: true, moveToFolderId: 'archive' } }));
    expect(first).toMatchObject({ isFlagged: true, folderId: 'archive' });
    expect(second).toBe(messages[1]);
  });
});

describe('the number of unread messages', () => {
  const row = rowOfConversation(BOX, conversation({ folderId: 'inbox', messageCount: 4, folderMessageCount: 3, unseenCount: 2 }));

  it('moves with the conversation', () => {
    expect(unseenDeltaOf([row], { moveToFolderId: 'archive' }, false)).toEqual({ inbox: -2, archive: 2 });
    expect(unseenDeltaOf([row], { isSeen: true, moveToFolderId: 'archive' }, false)).toEqual({ inbox: -2 });
    expect(unseenDeltaOf([row], { isSeen: false }, false)).toEqual({ inbox: 1 });
    expect(unseenDeltaOf([row], {}, true)).toEqual({ inbox: -2 });
  });

  it('never falls below nothing', () => {
    const [inbox] = editedFolders([folder({ id: 'inbox', unseenCount: 1 })], edit(row, { unseenDelta: { inbox: -5 } }));
    expect(inbox?.unseenCount).toBe(0);
  });
});
