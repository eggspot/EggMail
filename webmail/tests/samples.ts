import type { Contact, Conversation, Folder, Mailbox, Message, MessageSummary } from '../src/api/types';

export const LAN: Contact = { name: 'Trần Thị Lan', address: 'lan@gommoc.example' };
export const MINH: Contact = { name: 'Nguyễn Hoàng Minh', address: 'minh@thienthanh.example' };

const idOf = (text: string) => text.padEnd(32, '0');

export function mailbox(change: Partial<Mailbox> = {}): Mailbox {
  return {
    id: idOf('b1'),
    address: LAN.address,
    displayName: LAN.name ?? '',
    aliases: [],
    permission: 'manage',
    isShared: false,
    status: 'active',
    quotaBytes: 1000,
    usedBytes: 10,
    messageCount: 1,
    unseenCount: 0,
    changeSequence: 1,
    ...change,
  };
}

export function folder(change: Partial<Folder> = {}): Folder {
  return { id: idOf('f1'), role: 'inbox', name: 'inbox', messageCount: 1, unseenCount: 0, changeSequence: 1, ...change };
}

export function summary(change: Partial<MessageSummary> = {}): MessageSummary {
  return {
    id: idOf('a1'),
    threadId: idOf('c1'),
    folderId: idOf('f1'),
    kind: 'received',
    receivedAt: '2026-12-01T08:00:00Z',
    sentAt: '2026-12-01T08:00:00Z',
    subject: 'Offer',
    from: MINH,
    recipients: [LAN],
    recipientCount: 1,
    snippet: 'Hello',
    size: 100,
    isSeen: true,
    isFlagged: false,
    isAnswered: false,
    isForwarded: false,
    isDraft: false,
    attachmentCount: 0,
    deliveryState: null,
    keywords: [],
    isExternal: false,
    changeSequence: 1,
    ...change,
  };
}

export function message(change: Partial<Message> = {}): Message {
  return {
    ...summary(),
    sender: null,
    replyTo: [],
    to: [LAN],
    cc: [],
    bcc: [],
    messageId: '<1@thienthanh.example>',
    inReplyTo: null,
    references: [],
    text: 'Hello',
    html: null,
    isTruncated: false,
    attachments: [],
    verdict: null,
    delivery: null,
    draft: null,
    receiptAskedBy: null,
    asksForReceipt: false,
    unsubscribe: null,
    hasInvitation: false,
    ...change,
  };
}

export function conversation(change: Partial<Conversation> = {}): Conversation {
  const latest = summary();
  return {
    id: latest.threadId,
    folderId: latest.folderId,
    latestAt: latest.receivedAt,
    messageCount: 1,
    folderMessageCount: 1,
    unseenCount: 0,
    participants: [{ ...MINH, isMe: false }],
    isFlagged: false,
    hasDraft: false,
    hasAttachment: false,
    keywords: [],
    latest,
    ...change,
  };
}
