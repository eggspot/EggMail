import type { Contact, Conversation, DeliveryState, Folder, MailChange, MessageSummary, Participant } from '../api/types';

export interface Row {
  key: string;
  mailboxId: string;
  threadId: string;
  folderId: string;
  messageIds: string[] | null;
  messageCount: number;
  folderMessageCount: number;
  unseenCount: number;
  isFlagged: boolean;
  hasAttachment: boolean;
  hasDraft: boolean;
  latestAt: string;
  participants: Participant[];
  recipients: Contact[];
  deliveryState: DeliveryState | null;
  keywords: string[];
  latest: MessageSummary;
}

export interface KeywordChange {
  add: string[];
  remove: string[];
}

export interface MailEdit {
  mailboxId: string;
  folderId: string | null;
  threadIds: string[];
  messageIds: string[] | null;
  change: MailChange;
  isRemoval: boolean;
  unseenDelta: Record<string, number>;
  keywords?: KeywordChange;
}

function withKeywords(keywords: string[], { add, remove }: KeywordChange): string[] {
  return [...new Set([...keywords.filter((keyword) => !remove.includes(keyword)), ...add])];
}

export function rowOfConversation(mailboxId: string, conversation: Conversation): Row {
  const { latest } = conversation;
  return {
    key: `${conversation.folderId}/${conversation.id}`,
    mailboxId,
    threadId: conversation.id,
    folderId: conversation.folderId,
    messageIds: null,
    messageCount: conversation.messageCount,
    folderMessageCount: conversation.folderMessageCount,
    unseenCount: conversation.unseenCount,
    isFlagged: conversation.isFlagged,
    hasAttachment: conversation.hasAttachment,
    hasDraft: conversation.hasDraft,
    latestAt: conversation.latestAt,
    participants: conversation.participants,
    recipients: latest.recipients,
    deliveryState: latest.deliveryState,
    keywords: conversation.keywords,
    latest,
  };
}

function participantOf(message: MessageSummary): Participant[] {
  if (!message.from) return [];
  return [{ ...message.from, isMe: message.kind === 'sent' || message.kind === 'draft' }];
}

export function rowOfMessages(mailboxId: string, messages: [MessageSummary, ...MessageSummary[]], key: string): Row {
  const [latest] = messages;
  const people = new Map<string, Participant>();
  for (const person of messages.toReversed().flatMap(participantOf)) people.set(person.address.toLowerCase(), person);
  return {
    key,
    mailboxId,
    threadId: latest.threadId,
    folderId: latest.folderId,
    messageIds: messages.map((message) => message.id),
    messageCount: messages.length,
    folderMessageCount: messages.length,
    unseenCount: messages.filter((message) => !message.isSeen).length,
    isFlagged: messages.some((message) => message.isFlagged),
    hasAttachment: messages.some((message) => message.attachmentCount > 0),
    hasDraft: messages.some((message) => message.isDraft),
    latestAt: latest.receivedAt,
    participants: [...people.values()],
    recipients: latest.recipients,
    deliveryState: latest.deliveryState,
    keywords: [...new Set(messages.flatMap((message) => message.keywords))],
    latest,
  };
}

export function rowsOfMessages(mailboxId: string, messages: MessageSummary[]): Row[] {
  const groups = new Map<string, [MessageSummary, ...MessageSummary[]]>();
  for (const message of messages) {
    const key = `${message.folderId}/${message.threadId}`;
    const group = groups.get(key);
    if (group) group.push(message);
    else groups.set(key, [message]);
  }
  return [...groups].map(([key, group]) => rowOfMessages(mailboxId, group, key));
}

export function rowsOfDrafts(mailboxId: string, drafts: MessageSummary[]): Row[] {
  return drafts.map((draft) => rowOfMessages(mailboxId, [draft], draft.id));
}

function touches(edit: MailEdit, row: Row): boolean {
  if (edit.mailboxId !== row.mailboxId || !edit.threadIds.includes(row.threadId)) return false;
  if (edit.folderId !== null && edit.folderId !== row.folderId) return false;
  const { messageIds } = edit;
  return !messageIds || !row.messageIds || row.messageIds.some((id) => messageIds.includes(id));
}

function afterLeaving(row: Row, edit: MailEdit): Row | null {
  const left = edit.messageIds;
  if (!left) return null;
  if (row.messageIds) {
    const kept = row.messageIds.filter((id) => !left.includes(id));
    return kept.length ? { ...row, messageIds: kept, messageCount: kept.length, folderMessageCount: kept.length } : null;
  }
  const folderMessageCount = row.folderMessageCount - left.length;
  return folderMessageCount > 0 ? { ...row, folderMessageCount, messageCount: row.messageCount - left.length } : null;
}

export function editedRow(row: Row, edit: MailEdit, isListOfOneFolder: boolean, discarded: Set<string>): Row | null {
  if (!touches(edit, row)) return row;
  const { isSeen, isFlagged, moveToFolderId } = edit.change;
  if (edit.isRemoval) return afterLeaving(row, edit);
  let edited = row;
  if (isSeen !== undefined) {
    const some = edit.messageIds?.length ?? row.folderMessageCount;
    const unseenCount = isSeen
      ? Math.max(0, row.unseenCount - some)
      : Math.min(row.folderMessageCount, row.unseenCount + some);
    edited = { ...edited, unseenCount: isSeen && !edit.messageIds ? 0 : unseenCount };
  }
  if (isFlagged !== undefined) edited = { ...edited, isFlagged };
  if (edit.keywords) edited = { ...edited, keywords: withKeywords(edited.keywords, edit.keywords) };
  if (moveToFolderId === undefined || moveToFolderId === row.folderId) return edited;
  if (isListOfOneFolder || discarded.has(moveToFolderId)) return afterLeaving(edited, edit);
  return { ...edited, folderId: moveToFolderId };
}

export function editedMessages(messages: MessageSummary[], edit: MailEdit): MessageSummary[] {
  const isMeant = (message: MessageSummary) =>
    edit.threadIds.includes(message.threadId) &&
    (edit.messageIds ? edit.messageIds.includes(message.id) : message.folderId === edit.folderId);
  if (!messages.some(isMeant)) return messages;
  if (edit.isRemoval) return messages.filter((message) => !isMeant(message));
  const { isSeen, isFlagged, moveToFolderId } = edit.change;
  const { keywords } = edit;
  return messages.map((message) =>
    isMeant(message)
      ? {
          ...message,
          isSeen: isSeen ?? message.isSeen,
          isFlagged: isFlagged ?? message.isFlagged,
          keywords: keywords ? withKeywords(message.keywords, keywords) : message.keywords,
          folderId: moveToFolderId ?? message.folderId,
        }
      : message,
  );
}

export function editedFolders(folders: Folder[], edit: MailEdit): Folder[] {
  return folders.map((folder) => {
    const delta = edit.unseenDelta[folder.id];
    return delta ? { ...folder, unseenCount: Math.max(0, folder.unseenCount + delta) } : folder;
  });
}

export function unseenDeltaOf(rows: Row[], change: MailChange, isRemoval: boolean): Record<string, number> {
  const delta: Record<string, number> = {};
  const add = (folderId: string, count: number) => {
    if (count) delta[folderId] = (delta[folderId] ?? 0) + count;
  };
  for (const row of rows) {
    let unseen = row.unseenCount;
    if (change.isSeen === true) {
      add(row.folderId, -unseen);
      unseen = 0;
    } else if (change.isSeen === false) {
      add(row.folderId, row.folderMessageCount - unseen);
      unseen = row.folderMessageCount;
    }
    if (isRemoval || (change.moveToFolderId && change.moveToFolderId !== row.folderId)) {
      add(row.folderId, -unseen);
      if (change.moveToFolderId) add(change.moveToFolderId, unseen);
    }
  }
  return delta;
}
