import { invalid, listing, missing, newId, refuseFor } from '../http.mjs';

const nowText = () => new Date().toISOString();
const AUTO_REPLY = { isOn: false, startsAt: null, endsAt: null, subject: '', text: '', onlyCompany: false };

function without(items, id, what) {
  const kept = items.filter((item) => item.id !== id);
  return kept.length === items.length ? missing(what) : kept;
}

export function addOrganizingRoutes(router, state) {
  const at = (method, path, answer, permission = 'send') =>
    router.add(method, `mail/mailboxes/{id}${path}`, answer, { permission });
  const crud = (path, list, make, permission = 'send') => {
    const [, name] = path.split('/');
    at('GET', path, ({ mailbox }) => listing(mailbox[list]), 'read');
    at(
      'POST',
      path,
      (context) => {
        const item = { id: newId(), ...make(context) };
        context.mailbox[list].push(item);
        return { status: 201, body: item };
      },
      permission,
    );
    const change = (context) => {
      const item = context.mailbox[list].find(({ id }) => id === context.params.itemId) ?? missing(name);
      return Object.assign(item, make(context, item));
    };
    at('PUT', `${path}/{itemId}`, change, permission);
    at('PATCH', `${path}/{itemId}`, change, permission);
    at(
      'DELETE',
      `${path}/{itemId}`,
      ({ mailbox, params }) => {
        const gone = mailbox[list].find(({ id }) => id === params.itemId);
        mailbox[list] = without(mailbox[list], params.itemId, name);
        for (const message of mailbox.messages) message.keywords = message.keywords.filter((keyword) => keyword !== gone.keyword);
        mailbox.announce();
      },
      permission,
    );
  };

  crud('/labels', 'labels', ({ mailbox, body }, known) => {
    const name = (body.name ?? known?.name ?? '').trim();
    if (!name) invalid('name', 'Use 1 to 50 characters.');
    if (mailbox.labels.some((label) => label !== known && label.name.toLowerCase() === name.toLowerCase())) refuseFor('name_taken');
    return { name, color: body.color ?? known?.color ?? 'gray', keyword: known?.keyword ?? `label-${newId()}` };
  });
  crud('/templates', 'templates', ({ body }) => ({ name: body.name, subject: body.subject ?? '', html: body.html ?? '' }));
  crud('/rules', 'rules', ({ body }) => ({ ...body, changedAt: nowText() }), 'manage');
  crud('/senders', 'senders', ({ body }) => {
    if (!body.sender.includes('.')) invalid('sender', 'Enter an address or a domain, such as shop.example.');
    return { ...body, createdAt: nowText() };
  });

  at('GET', '/auto-reply', ({ mailbox }) => mailbox.autoReply ?? AUTO_REPLY, 'read');
  at('PUT', '/auto-reply', ({ mailbox, body }) => (mailbox.autoReply = body), 'manage');
  at('GET', '/forwarding', ({ mailbox }) => mailbox.forwarding ?? { addresses: [], keepsCopy: true }, 'read');
  at('PUT', '/forwarding', ({ mailbox, body }) => (mailbox.forwarding = body), 'manage');

  at('GET', '/quarantine', ({ mailbox }) => listing(mailbox.held), 'read');
  const decide = ({ mailbox, params }) => {
    const held = mailbox.held.find(({ id }) => id === params.messageId) ?? missing('message');
    mailbox.held = mailbox.held.filter((other) => other !== held);
    return held;
  };
  at('POST', '/quarantine/{messageId}/release', (context) => {
    const { from, subject } = decide(context);
    const { mailbox } = context;
    const to = [{ name: mailbox.displayName, address: mailbox.address }];
    mailbox.add({ from: { address: from }, to, subject, text: subject, isSeen: false });
    mailbox.announce();
  });
  at('DELETE', '/quarantine/{messageId}', (context) => void decide(context));
  router.add('GET', 'mail/moderation', () => listing(state.waitingForGroups));
  const settle = ({ params }) => {
    state.waitingForGroups = without(state.waitingForGroups, params.messageId, 'message');
  };
  router.add('POST', 'mail/moderation/{messageId}/release', settle);
  router.add('DELETE', 'mail/moderation/{messageId}', settle);

  const setTimer = (mailbox, messageId, kind, dueAt, folderId = null) => {
    if (!(new Date(dueAt) > new Date())) invalid(kind === 'send' ? 'sendAt' : 'until', 'Must be in the future.');
    mailbox.timers = mailbox.timers.filter((timer) => timer.messageId !== messageId);
    const timer = { messageId, kind, dueAt };
    mailbox.timers.push({ ...timer, folderId });
    return timer;
  };
  at('GET', '/timers', ({ mailbox }) => listing(mailbox.timers.map(({ folderId: _folderId, ...timer }) => timer)), 'read');
  at('POST', '/messages/snooze', ({ mailbox, body }) => {
    const snoozed = mailbox.ensureFolder('snoozed');
    const timers = mailbox.targets(body).map((message) => {
      const timer = setTimer(mailbox, message.id, 'snooze', body.until, message.folderId);
      mailbox.move(message, snoozed.id);
      return timer;
    });
    mailbox.announce();
    return listing(timers);
  });
  at('POST', '/drafts/{messageId}/schedule', ({ mailbox, params, body }) => {
    const draft = mailbox.get(params.messageId) ?? missing('draft');
    const timer = setTimer(mailbox, draft.id, 'send', body.sendAt);
    mailbox.move(draft, mailbox.ensureFolder('scheduled').id);
    mailbox.announce();
    return timer;
  });
  at('DELETE', '/drafts/{messageId}/schedule', ({ mailbox, params }) => {
    if (!mailbox.timers.some((timer) => timer.messageId === params.messageId)) refuseFor('not_scheduled');
    mailbox.timers = mailbox.timers.filter((timer) => timer.messageId !== params.messageId);
    mailbox.move(mailbox.get(params.messageId), mailbox.folder('drafts').id);
    mailbox.announce();
  });

  const messageOf = ({ mailbox, params }) => mailbox.get(params.messageId) ?? missing('message');
  at('POST', '/messages/{messageId}/receipt', (context) => {
    const message = messageOf(context);
    if (!message.receiptAskedBy) refuseFor('no_receipt_asked');
    message.receiptAskedBy = null;
    message.isReceiptSent = context.body.isSent;
  });
  at('POST', '/messages/{messageId}/unsubscribe', (context) => {
    const message = messageOf(context);
    context.mailbox.touch(message, { keywords: [...message.keywords, '$unsubscribed'] });
  });
  at(
    'GET',
    '/messages/{messageId}/invitation',
    (context) => {
      const { invitation } = messageOf(context);
      if (!invitation) missing('invitation');
      const eventId = state.events.find(({ uid }) => uid === invitation.event.uid)?.id ?? null;
      return { method: 'request', canAnswer: true, isOutdated: false, conflicts: [], eventId, ...invitation };
    },
    'read',
  );
  at('POST', '/messages/{messageId}/invitation', (context) => {
    const { invitation } = messageOf(context);
    const { answer } = context.body;
    invitation.myAnswer = answer;
    const { event } = invitation;
    event.attendees = event.attendees.map((attendee) => (attendee.isMe ? { ...attendee, answer } : attendee));
    state.events = state.events.filter(({ uid }) => uid !== event.uid);
    if (answer !== 'declined') state.addEvent({ ...event, myAnswer: answer, isOrganizer: false });
  });
}

