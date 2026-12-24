import { newId } from './http.mjs';

const ROLES = ['inbox', 'sent', 'drafts', 'archive', 'spam', 'trash'];
const SNIPPET = 160;

export const textOf = (html) =>
  html
    .replace(/<style[\s\S]*?<\/style>/gi, ' ')
    .replace(/<[^>]*>/g, ' ')
    .replace(/&nbsp;/g, ' ')
    .replace(/&lt;/g, '<')
    .replace(/&gt;/g, '>')
    .replace(/&amp;/g, '&')
    .replace(/\s+/g, ' ')
    .trim();

export const plain = (text) =>
  text
    .normalize('NFD')
    .replace(/\p{M}/gu, '')
    .replace(/đ/g, 'd')
    .replace(/Đ/g, 'D')
    .toLowerCase();

export class MockMailbox {
  sequence = 1;
  messages = [];
  removals = [];
  approvals = [];
  labels = [];
  rules = [];
  templates = [];
  senders = [];
  timers = [];
  held = [];
  signature = { html: '', onNewMail: true, onReplies: false };
  imports = [];

  constructor({ address, displayName, permission = 'manage', isShared = false, quotaBytes = 5_000_000_000 }, onChange) {
    Object.assign(this, { id: newId(), address, displayName, permission, isShared, quotaBytes, onChange });
    this.folders = ROLES.map((role) => ({ id: newId(), role, name: role, changeSequence: 1 }));
  }

  get domain() {
    return this.address.split('@')[1];
  }

  folder(roleOrName) {
    return this.folders.find((folder) => folder.role === roleOrName || (!folder.role && folder.name === roleOrName));
  }

  ensureFolder(role) {
    const known = this.folder(role);
    if (known) return known;
    const folder = { id: newId(), role, name: role, changeSequence: this.next() };
    this.folders.push(folder);
    return folder;
  }

  addFolder(name) {
    const folder = { id: newId(), role: null, name, changeSequence: this.next() };
    this.folders.push(folder);
    return folder;
  }

  next() {
    this.sequence += 1;
    return this.sequence;
  }

  add({ folder = 'inbox', threadId, at = new Date(), from, to = [], cc = [], bcc = [], subject = null, html = null, text, ...rest }) {
    const id = newId();
    const message = {
      id,
      threadId: threadId ?? newId(),
      folderId: this.folder(folder).id,
      kind: 'received',
      receivedAt: new Date(at).toISOString(),
      sentAt: new Date(at).toISOString(),
      subject,
      from,
      to,
      cc,
      bcc,
      html,
      text: text ?? (html === null ? '' : textOf(html)),
      isSeen: true,
      isFlagged: false,
      isAnswered: false,
      isForwarded: false,
      isDraft: false,
      files: [],
      verdict: null,
      delivery: null,
      draft: null,
      keywords: [],
      isExternal: false,
      receiptAskedBy: null,
      asksForReceipt: false,
      unsubscribe: null,
      invitation: null,
      changeSequence: this.next(),
      ...rest,
    };
    this.messages.push(message);
    return message;
  }

  announce() {
    this.onChange(this);
  }

  get(id) {
    return this.messages.find((message) => message.id === id);
  }

  touch(message, change) {
    Object.assign(message, change, { changeSequence: this.next() });
    return message;
  }

  move(message, folderId) {
    const previousFolderId = message.folderId;
    if (previousFolderId === folderId) return;
    this.timers = this.timers.filter((timer) => timer.messageId !== message.id || timer.folderId === previousFolderId || timer.folderId === null);
    const sequence = this.next();
    this.removals.push({ messageId: message.id, folderId: previousFolderId, wasMoved: true, changeSequence: sequence });
    Object.assign(message, { folderId, changeSequence: sequence });
  }

  remove(message) {
    this.messages = this.messages.filter((other) => other !== message);
    this.approvals = this.approvals.filter(({ draftId }) => draftId !== message.id);
    const { id: messageId, folderId } = message;
    this.removals.push({ messageId, folderId, wasMoved: false, changeSequence: this.next() });
  }

  targets({ messageIds, threads }) {
    if (messageIds) return messageIds.map((id) => this.get(id)).filter(Boolean);
    return this.messages.filter((each) => each.folderId === threads.folderId && threads.ids.includes(each.threadId));
  }

  describeFolder({ id, role, name, changeSequence }) {
    const inside = this.messages.filter((message) => message.folderId === id);
    const unseenCount = inside.filter((message) => !message.isSeen).length;
    return { id, role, name, messageCount: inside.length, unseenCount, changeSequence };
  }

  describe() {
    const usedBytes = 1_240_000_000 + this.messages.reduce((sum, message) => sum + sizeOf(message), 0);
    return {
      id: this.id,
      address: this.address,
      displayName: this.displayName,
      aliases: [],
      permission: this.permission,
      isShared: this.isShared,
      status: 'active',
      quotaBytes: this.quotaBytes,
      usedBytes,
      messageCount: this.messages.length,
      unseenCount: this.describeFolder(this.folder('inbox')).unseenCount,
      changeSequence: this.sequence,
    };
  }

  newestFirst(messages = this.messages) {
    return [...messages].sort((a, b) => b.receivedAt.localeCompare(a.receivedAt) || b.id.localeCompare(a.id));
  }

  conversations(folderId) {
    const threads = new Map();
    for (const message of this.newestFirst().filter((each) => each.folderId === folderId)) {
      threads.set(message.threadId, [...(threads.get(message.threadId) ?? []), message]);
    }
    return [...threads].map(([id, messages]) => this.conversation(id, folderId, messages));
  }

  conversation(id, folderId, inFolder) {
    const [latest] = inFolder;
    const isShown = (message) => message.folderId === folderId || !this.isDiscarded(message);
    const messages = this.newestFirst().filter((message) => message.threadId === id && isShown(message));
    const people = new Map();
    for (const { from, isDraft } of messages.toReversed()) {
      if (from && !isDraft) people.set(from.address, { ...from, isMe: from.address === this.address });
    }
    return {
      id,
      folderId,
      latestAt: latest.receivedAt,
      messageCount: messages.length,
      folderMessageCount: inFolder.length,
      unseenCount: inFolder.filter((message) => !message.isSeen).length,
      participants: [...people.values()],
      isFlagged: messages.some((message) => message.isFlagged),
      hasDraft: messages.some((message) => message.isDraft),
      hasAttachment: messages.some((message) => message.files.length > 0),
      keywords: [...new Set(messages.flatMap((message) => message.keywords))],
      latest: summaryOf(latest),
    };
  }

  isDiscarded({ folderId }) {
    return [this.folder('trash').id, this.folder('spam').id].includes(folderId);
  }

  thread(threadId, folderId) {
    const messages = this.messages.filter((message) => message.threadId === threadId);
    const shown = messages.filter((message) => (folderId ? message.folderId === folderId : !this.isDiscarded(message)));
    return shown.sort((a, b) => a.receivedAt.localeCompare(b.receivedAt)).map(summaryOf);
  }

  search(query) {
    const wanted = readQuery(query, this);
    return this.newestFirst()
      .filter((message) => wanted.every((matches) => matches(message)))
      .map(summaryOf);
  }

  changes(since) {
    const later = (each) => each.changeSequence > since;
    return {
      nextSince: this.sequence,
      hasMore: false,
      needsResync: false,
      folders: this.folders.map((folder) => this.describeFolder(folder)),
      messages: this.messages.filter(later).map(summaryOf),
      removals: this.removals.filter(later),
    };
  }
}

function readQuery({ q = '', label, folderId, from, seen, flagged, attachment, after, before, includeDiscarded }, mailbox) {
  const tests = [];
  const add = (test) => tests.push(test);
  let isEverywhere = includeDiscarded === 'true';
  const inFolder = (name) => mailbox.folders.find((folder) => plain(folder.role ?? folder.name) === plain(name));
  const isFrom = (words) => (message) => plain(`${message.from?.name ?? ''} ${message.from?.address ?? ''}`).includes(plain(words));
  const wordsLeft = q.replace(/(\w+):("[^"]*"|\S+)/g, (whole, operator, quoted) => {
    const value = quoted.replace(/^"|"$/g, '');
    if (operator === 'from') add(isFrom(value));
    else if (operator === 'label') add((message) => message.keywords.includes(mailbox.labels.find(({ name }) => plain(name) === plain(value))?.keyword));
    else if (operator === 'has') add((message) => message.files.length > 0);
    else if (operator === 'is') add((message) => ({ unread: !message.isSeen, read: message.isSeen, flagged: message.isFlagged })[value]);
    else if (operator === 'before') add((message) => message.receivedAt < value);
    else if (operator === 'after') add((message) => message.receivedAt >= value);
    else if (operator === 'in' && value === 'anywhere') isEverywhere = true;
    else if (operator === 'in') add((message) => message.folderId === inFolder(value)?.id);
    else return whole;
    if (operator === 'in') isEverywhere = true;
    return '';
  });
  for (const word of plain(wordsLeft).split(/\s+/).filter(Boolean)) {
    add((message) => {
      const people = [message.from, ...message.to, ...message.cc].filter(Boolean);
      const names = people.map((person) => `${person.name ?? ''} ${person.address}`);
      const files = message.files.map((file) => file.fileName);
      const all = plain([message.subject ?? '', message.text, ...names, ...files].join(' '));
      return all.split(/[^\p{L}\p{N}@.]+/u).some((each) => each.startsWith(word)) || all.includes(` ${word}`);
    });
  }
  if (folderId) add((message) => message.folderId === folderId);
  if (label) add((message) => message.keywords.includes(label));
  if (from) add(isFrom(from));
  if (seen !== undefined) add((message) => message.isSeen === (seen === 'true'));
  if (flagged !== undefined) add((message) => message.isFlagged === (flagged === 'true'));
  if (attachment !== undefined) add((message) => message.files.length > 0 === (attachment === 'true'));
  if (after) add((message) => message.receivedAt >= after);
  if (before) add((message) => message.receivedAt < before);
  if (!isEverywhere && !folderId) add((message) => !mailbox.isDiscarded(message));
  return tests;
}

export function sizeOf(message) {
  const files = message.files.reduce((sum, file) => sum + file.content.length, 0);
  return 900 + (message.html?.length ?? 0) + message.text.length + files;
}

export function summaryOf(message) {
  const recipients = [...message.to, ...message.cc, ...message.bcc];
  const { id, threadId, folderId, kind, receivedAt, sentAt, subject, from, changeSequence } = message;
  const { isSeen, isFlagged, isAnswered, isForwarded, isDraft, keywords, isExternal } = message;
  return {
    id,
    threadId,
    folderId,
    kind,
    receivedAt,
    sentAt,
    subject,
    from,
    recipients: recipients.slice(0, 5),
    recipientCount: recipients.length,
    snippet: message.text.slice(0, SNIPPET),
    size: sizeOf(message),
    isSeen,
    isFlagged,
    isAnswered,
    isForwarded,
    isDraft,
    attachmentCount: message.files.length,
    deliveryState: message.delivery?.state ?? null,
    keywords,
    isExternal,
    changeSequence,
  };
}

export const attachmentsOf = (message) =>
  message.files.map(({ content, ...file }, index) => ({ section: String(index + 2), size: content.length, ...file }));

export function wholeOf(message) {
  return {
    ...summaryOf(message),
    sender: null,
    replyTo: message.replyTo ?? [],
    to: message.to,
    cc: message.cc,
    bcc: message.bcc,
    messageId: `<${message.id}@mock.example>`,
    inReplyTo: null,
    references: [],
    text: message.html === null ? message.text : null,
    html: message.html,
    isTruncated: false,
    attachments: attachmentsOf(message),
    verdict: message.verdict,
    delivery: message.delivery,
    draft: message.draft,
    receiptAskedBy: message.receiptAskedBy,
    asksForReceipt: message.asksForReceipt,
    unsubscribe: message.unsubscribe,
    hasInvitation: message.invitation !== null,
  };
}
