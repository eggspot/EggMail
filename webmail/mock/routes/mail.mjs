import { attachmentsOf, plain, summaryOf, wholeOf } from '../mailbox.mjs';
import { invalid, listing, missing, newId, page, refuseFor } from '../http.mjs';

const MOST_FOLDERS = 200;

const isStandardName = (mailbox, name) => mailbox.folders.some((folder) => plain(folder.name) === plain(name));

export function addMailRoutes(router, state) {
  const read = (path) => `mail/mailboxes/{id}${path}`;
  const at = (method, path, answer, permission = 'send') => router.add(method, read(path), answer, { permission });
  const messageOf = (mailbox, id) => mailbox.get(id) ?? missing('message');
  const folderOf = (mailbox, id) => mailbox.folders.find((folder) => folder.id === id) ?? missing('folder');
  const ownFolder = (mailbox, id) => {
    const folder = folderOf(mailbox, id);
    if (folder.role || mailbox.folders.some((other) => other.name.startsWith(`${folder.name}/`))) refuseFor('protected_folder');
    return folder;
  };

  router.add('GET', 'mail/mailboxes', ({ session }) => listing(state.mailboxesOf(session.user).map((each) => each.describe())));
  router.add('POST', 'mailboxes', ({ session, body }) => {
    if (state.mailboxes.some((mailbox) => mailbox.address === body.address)) refuseFor('address_taken');
    const { id, address } = state.addMailbox(body.address, body.displayName, session.user);
    return { status: 201, body: { id, address } };
  });
  router.add('GET', 'mail/events', ({ session, response }) => state.follow(session.user, response), { isStream: true });
  router.add('GET', 'mail/mailboxes/{id}', ({ mailbox }) => mailbox.describe(), { permission: 'read' });

  at('GET', '/members', ({ mailbox, session }) => listing(state.membersOf(mailbox, session.user)), 'read');
  at('GET', '/signature', ({ mailbox }) => mailbox.signature, 'read');
  at('PUT', '/signature', ({ mailbox, body }) => (mailbox.signature = { ...mailbox.signature, ...body }), 'manage');
  at(
    'GET',
    '/contacts',
    ({ mailbox, query }) => {
      const people = new Map();
      for (const message of mailbox.messages) {
        for (const person of [...message.to, ...message.cc, message.from].filter(Boolean)) people.set(person.address, person);
      }
      const wanted = plain(query.q ?? '');
      const found = [...people.values()].filter(({ name, address }) => plain(`${name ?? ''} ${address}`).includes(wanted));
      return listing(found.filter(({ address }) => address !== mailbox.address).slice(0, Number(query.limit) || 10));
    },
    'read',
  );

  at('GET', '/folders', ({ mailbox }) => listing(mailbox.folders.map((folder) => mailbox.describeFolder(folder))), 'read');
  at('POST', '/folders', ({ mailbox, body }) => {
    if (isStandardName(mailbox, body.name)) refuseFor('name_taken');
    if (mailbox.folders.length >= MOST_FOLDERS) refuseFor('too_many_folders');
    const folder = mailbox.addFolder(body.name);
    mailbox.announce();
    return { status: 201, body: mailbox.describeFolder(folder) };
  });
  at('PATCH', '/folders/{folderId}', ({ mailbox, params, body }) => {
    const folder = ownFolder(mailbox, params.folderId);
    if (folder.name !== body.name && isStandardName(mailbox, body.name)) refuseFor('name_taken');
    Object.assign(folder, { name: body.name, changeSequence: mailbox.next() });
    mailbox.announce();
    return mailbox.describeFolder(folder);
  });
  at('DELETE', '/folders/{folderId}', ({ mailbox, params }) => {
    const folder = ownFolder(mailbox, params.folderId);
    const trash = mailbox.folder('trash');
    for (const message of mailbox.messages.filter((each) => each.folderId === folder.id)) mailbox.move(message, trash.id);
    mailbox.folders = mailbox.folders.filter((other) => other !== folder);
    mailbox.next();
    mailbox.announce();
  });
  at('POST', '/folders/{folderId}/empty', ({ mailbox, params }) => {
    const folder = folderOf(mailbox, params.folderId);
    if (!['trash', 'spam'].includes(folder.role)) refuseFor('not_trash_or_spam');
    const gone = mailbox.messages.filter((message) => message.folderId === folder.id);
    gone.forEach((message) => mailbox.remove(message));
    mailbox.announce();
    return { deleted: gone.length, hasMore: false };
  });

  at('GET', '/threads', ({ mailbox, query }) => page(mailbox.conversations(query.folderId), query), 'read');
  at(
    'GET',
    '/threads/{threadId}',
    ({ mailbox, params, query }) => {
      const messages = mailbox.thread(params.threadId, query.folderId);
      return messages.length ? { id: params.threadId, messages } : missing('conversation');
    },
    'read',
  );
  at('GET', '/messages', ({ mailbox, query }) => page(mailbox.search(query), query), 'read');
  at('GET', '/messages/{messageId}', ({ mailbox, params }) => wholeOf(messageOf(mailbox, params.messageId)), 'read');
  at(
    'GET',
    '/messages/{messageId}/raw',
    ({ mailbox, params }) => {
      const { subject, from, text, id } = messageOf(mailbox, params.messageId);
      const source = `Message-ID: <${id}@mock.example>\r\nFrom: ${from.address}\r\nSubject: ${subject}\r\n\r\n${text}\r\n`;
      return { file: Buffer.from(source), fileName: 'message.eml', type: 'message/rfc822' };
    },
    'read',
  );
  at(
    'GET',
    '/messages/{messageId}/attachments/{section}',
    ({ mailbox, params }) => {
      const message = messageOf(mailbox, params.messageId);
      const index = attachmentsOf(message).findIndex(({ section }) => section === params.section);
      const file = message.files[index] ?? missing('attachment');
      return { file: file.content, fileName: file.fileName, type: 'application/octet-stream', originalType: file.contentType };
    },
    'read',
  );

  at('POST', '/messages/update', ({ mailbox, body }) => {
    const { isSeen, isFlagged, moveToFolderId, addLabelIds = [], removeLabelIds = [] } = body;
    const keywordsOf = (ids) => ids.map((id) => mailbox.labels.find((label) => label.id === id)?.keyword ?? invalid('addLabelIds', 'No such label.'));
    const [added, removed] = [keywordsOf(addLabelIds), keywordsOf(removeLabelIds)];
    if (moveToFolderId) folderOf(mailbox, moveToFolderId);
    const changed = mailbox.targets(body).map((message) => {
      const previousFolderId = message.folderId;
      if (isSeen !== undefined && message.isSeen !== isSeen) mailbox.touch(message, { isSeen });
      if (isFlagged !== undefined && message.isFlagged !== isFlagged) mailbox.touch(message, { isFlagged });
      if (moveToFolderId) mailbox.move(message, moveToFolderId);
      if (added.length || removed.length) {
        const kept = message.keywords.filter((keyword) => !removed.includes(keyword));
        mailbox.touch(message, { keywords: [...new Set([...kept, ...added])] });
      }
      const { id, threadId, folderId, changeSequence } = message;
      return { id, threadId, folderId, previousFolderId, isSeen: message.isSeen, isFlagged: message.isFlagged, keywords: message.keywords, changeSequence };
    });
    mailbox.announce();
    return { changed };
  });
  at('POST', '/messages/delete', ({ mailbox, body }) => {
    const gone = mailbox.targets(body);
    const allowed = ['trash', 'spam', 'drafts'].map((role) => mailbox.folder(role).id);
    if (gone.some((message) => !allowed.includes(message.folderId))) refuseFor('not_in_trash');
    gone.forEach((message) => mailbox.remove(message));
    mailbox.announce();
    return { deleted: gone.length };
  });
  at('GET', '/changes', ({ mailbox, query }) => mailbox.changes(Number(query.since) || 0), 'read');
}

const ADDRESS = /^(?:"?([^"<]*)"?\s*<([^<>\s]+@[^<>\s]+)>|([^<>\s]+@[^<>\s]+))$/;

function personOf(typed) {
  const found = ADDRESS.exec(typed.trim());
  if (!found) return { address: typed.trim() };
  const name = found[1]?.trim();
  return { ...(name && { name }), address: found[2] ?? found[3] };
}

export function addWritingRoutes(router, state) {
  const at = (method, path, answer, permission = 'send') =>
    router.add(method, `mail/mailboxes/{id}${path}`, answer, { permission });

  const filesOf = (mailbox, sources = []) =>
    sources.map((source) => {
      const isInline = Boolean(source.contentId);
      const contentId = source.contentId ?? null;
      if (source.uploadId) {
        const { fileName, contentType, content } = state.uploads.get(source.uploadId) ?? missing('upload');
        return { fileName, contentType, content, isInline, contentId };
      }
      const message = mailbox.get(source.messageId) ?? missing('message');
      const index = attachmentsOf(message).findIndex(({ section }) => section === source.section);
      return { ...(message.files[index] ?? missing('attachment')), isInline, contentId };
    });

  const compose = (mailbox, body) => {
    const original = body.original && mailbox.get(body.original.id);
    return {
      from: { name: mailbox.displayName, address: mailbox.address },
      to: (body.to ?? []).map(personOf),
      cc: (body.cc ?? []).map(personOf),
      bcc: (body.bcc ?? []).map(personOf),
      subject: body.subject || null,
      html: body.html ?? null,
      files: filesOf(mailbox, body.attachments),
      threadId: original?.threadId,
    };
  };

  const saveDraft = (mailbox, body, replacedId) => {
    const replaced = replacedId && (mailbox.get(replacedId) ?? missing('draft'));
    const composed = compose(mailbox, body);
    const draft = mailbox.add({
      ...composed,
      threadId: composed.threadId ?? replaced?.threadId,
      folder: 'drafts',
      kind: 'draft',
      isDraft: true,
      asksForReceipt: body.asksForReceipt ?? false,
      draft: { to: body.to ?? [], cc: body.cc ?? [], bcc: body.bcc ?? [], original: body.original ?? null },
    });
    if (replaced) {
      const approval = mailbox.approvals.find((each) => each.draftId === replaced.id);
      if (approval) approval.draftId = draft.id;
      mailbox.remove(replaced);
    }
    mailbox.announce();
    return { ...summaryOf(draft), attachments: attachmentsOf(draft) };
  };

  const send = (mailbox, body) => {
    const everybody = [...(body.to ?? []), ...(body.cc ?? []), ...(body.bcc ?? [])].map(personOf);
    if (!everybody.length) invalid('to', 'Name at least one recipient.');
    const recipients = everybody.map(({ address }) => ({ address, state: 'queued' }));
    const composed = compose(mailbox, body);
    const draft = body.draftId && mailbox.get(body.draftId);
    const sent = mailbox.add({
      ...composed,
      threadId: composed.threadId ?? draft?.threadId,
      folder: 'sent',
      kind: 'sent',
      delivery: { state: 'queued', recipients },
    });
    if (draft) mailbox.remove(draft);
    const original = body.original && mailbox.get(body.original.id);
    if (original) mailbox.touch(original, body.original.action === 'reply' ? { isAnswered: true } : { isForwarded: true });
    mailbox.announce();
    state.deliver(mailbox, sent);
    return { status: 202, body: { id: sent.id, threadId: sent.threadId, status: 'queued' } };
  };

  router.add(
    'POST',
    'mail/mailboxes/{id}/uploads',
    ({ request, raw, query }) => {
      const upload = {
        id: newId(),
        fileName: query.fileName,
        contentType: request.headers['content-type'] ?? 'application/octet-stream',
        size: raw.length,
        expiresAt: new Date(Date.now() + 86_400_000).toISOString(),
      };
      state.uploads.set(upload.id, { ...upload, content: raw });
      return { status: 201, body: upload };
    },
    { permission: 'send', isRaw: true },
  );
  at('DELETE', '/uploads/{uploadId}', ({ params }) => void state.uploads.delete(params.uploadId));
  at('POST', '/drafts', ({ mailbox, body }) => ({ status: 201, body: saveDraft(mailbox, body, body.draftId) }));
  at('PUT', '/drafts/{messageId}', ({ mailbox, params, body }) => saveDraft(mailbox, body, params.messageId));
  at('POST', '/send', ({ request, mailbox, body }) => {
    const key = `${mailbox.id} ${request.headers['idempotency-key'] ?? newId()}`;
    if (!state.sent.has(key)) state.sent.set(key, send(mailbox, body));
    return state.sent.get(key);
  });

  const approvalOf = (mailbox, id) => mailbox.approvals.find((each) => each.id === id) ?? refuseFor('already_decided');
  at(
    'GET',
    '/approvals',
    ({ mailbox }) => listing(mailbox.approvals.map((each) => ({ ...each, draft: summaryOf(mailbox.get(each.draftId)) }))),
    'read',
  );
  at('POST', '/approvals/{approvalId}/send', ({ mailbox, params, body }) => {
    const { draftId } = approvalOf(mailbox, params.approvalId);
    if (draftId !== body.draftId) refuseFor('draft_changed');
    const draft = mailbox.get(draftId);
    const attachments = attachmentsOf(draft).map(({ section, contentId }) => ({
      messageId: draftId,
      section,
      ...(contentId && { contentId }),
    }));
    return send(mailbox, { ...draft.draft, subject: draft.subject, html: draft.html, attachments, draftId });
  });
  at('POST', '/approvals/{approvalId}/discard', ({ mailbox, params }) => {
    mailbox.remove(mailbox.get(approvalOf(mailbox, params.approvalId).draftId));
    mailbox.announce();
  });
}
